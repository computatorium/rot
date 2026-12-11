use rot_core::helper;
use rot_sys::process::run_tool;

pub const TEST_PAGE: &str = "/usr/share/cups/data/testprint";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Printer {
    pub name: String,
    pub state: String,
    pub enabled: bool,
    pub default: bool,
    pub uri: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub id: String,
    pub user: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub label: String,
    pub uri: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overview {
    pub printers: Vec<Printer>,
    pub jobs: Vec<Job>,
}

pub fn installed() -> bool {
    rot_sys::tools::find("lpstat").is_some() && rot_sys::tools::find("lpadmin").is_some()
}

fn sentence(rest: &str) -> String {
    rest.split_once('.')
        .map_or(rest, |(first, _)| first)
        .trim()
        .to_string()
}

pub fn parse_printers(lpstat_p: &str, lpstat_d: &str, lpstat_v: &str) -> Vec<Printer> {
    let default = lpstat_d
        .lines()
        .find_map(|l| l.strip_prefix("system default destination:"))
        .map(|n| n.trim().to_string());
    let uri_of = |name: &str| {
        lpstat_v
            .lines()
            .find_map(|l| {
                let (head, uri) = l.split_once(": ")?;
                (head.strip_prefix("device for ")? == name).then(|| uri.trim().to_string())
            })
            .unwrap_or_default()
    };
    lpstat_p
        .lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("printer ")?;
            let (name, state) = rest.split_once(' ')?;
            let state = state.strip_prefix("is ").unwrap_or(state);
            Some(Printer {
                name: name.to_string(),
                enabled: !state.contains("disabled"),
                state: sentence(state),
                default: default.as_deref() == Some(name),
                uri: uri_of(name),
            })
        })
        .collect()
}

pub fn parse_jobs(lpstat_o: &str) -> Vec<Job> {
    lpstat_o
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let id = w.next()?.to_string();
            id.rsplit_once('-')?.1.parse::<u32>().ok()?;
            Some(Job {
                id,
                user: w.next()?.to_string(),
                bytes: w.next()?.parse().unwrap_or(0),
            })
        })
        .collect()
}

pub fn overview() -> Result<Overview, String> {
    let printers = run_tool("lpstat", &["-p"]).unwrap_or_default();
    let default = run_tool("lpstat", &["-d"]).unwrap_or_default();
    let devices = run_tool("lpstat", &["-v"]).unwrap_or_default();
    if printers.is_empty() && !installed() {
        return Err("CUPS is not installed.".into());
    }
    Ok(Overview {
        printers: parse_printers(&printers, &default, &devices),
        jobs: parse_jobs(&run_tool("lpstat", &["-o"]).unwrap_or_default()),
    })
}

pub fn queue_name(label: &str) -> String {
    let name: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    name.trim_matches('_').chars().take(60).collect()
}

pub fn parse_found(lpinfo_v: &str, known: &[Printer]) -> Vec<Found> {
    lpinfo_v
        .lines()
        .filter_map(|l| {
            let uri = l.strip_prefix("network ")?.trim();
            let rest = SCHEMES.iter().find_map(|p| uri.strip_prefix(p))?;
            if known.iter().any(|k| k.uri == uri) {
                return None;
            }
            let host = rest.split(['/', '?']).next().unwrap_or(rest);
            let label = host.split("._").next().unwrap_or(host);
            let label = String::from_utf8_lossy(&crate::percent_decode_bytes(label)).into_owned();
            Some(Found {
                label,
                uri: uri.to_string(),
            })
        })
        .collect()
}

const SCHEMES: [&str; 3] = ["dnssd://", "ipp://", "ipps://"];

pub fn discover(known: &[Printer]) -> Result<Vec<Found>, String> {
    let out = helper::run(&["printer-discover"], None)?;
    Ok(parse_found(&out, known))
}

pub fn scan() -> Result<String, String> {
    run_tool("lpinfo", &["--include-schemes", "dnssd,ipp,ipps", "-v"])
}

pub fn add(label: &str, uri: &str) -> Result<(), String> {
    let name = queue_name(label);
    if name.is_empty() {
        return Err(format!("{label:?} cannot be used as a printer name"));
    }
    helper::run(&["printer-add", &name, uri], None).map(|_| ())
}

pub fn install_queue(name: &str, uri: &str) -> Result<(), String> {
    safe(name)?;
    queue_only(name)?;
    if !SCHEMES.iter().any(|s| uri.starts_with(s)) || uri.chars().any(char::is_control) {
        return Err(format!("{uri:?} is not a network printer address"));
    }
    run_tool(
        "lpadmin",
        &["-p", name, "-E", "-v", uri, "-m", "everywhere"],
    )
    .map(|_| ())
}

pub fn remove(name: &str) -> Result<(), String> {
    safe(name)?;
    queue_only(name)?;
    helper::run(&["printer-remove", name], None).map(|_| ())
}

pub fn drop_queue(name: &str) -> Result<(), String> {
    safe(name)?;
    queue_only(name)?;
    run_tool("lpadmin", &["-x", name]).map(|_| ())
}

pub fn set_default(name: &str) -> Result<(), String> {
    safe(name)?;
    run_tool("lpoptions", &["-d", name]).map(|_| ())
}

pub fn test_page(name: &str) -> Result<(), String> {
    safe(name)?;
    run_tool("lp", &["-d", name, TEST_PAGE]).map(|_| ())
}

pub fn cancel(job: &str) -> Result<(), String> {
    safe(job)?;
    run_tool("cancel", &[job]).map(|_| ())
}

fn queue_only(name: &str) -> Result<(), String> {
    let valid = !name.is_empty()
        && name.len() <= 127
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_graphic() && !matches!(c, '/' | '#' | '\\' | '\'' | '"'));
    if valid {
        Ok(())
    } else {
        Err(format!("{name:?} is not a queue name"))
    }
}

fn safe(name: &str) -> Result<(), String> {
    if name.is_empty() || name.starts_with('-') || name.chars().any(char::is_whitespace) {
        Err(format!("{name:?} is not a printer or job name"))
    } else {
        Ok(())
    }
}

const SUBMIT_TOOL: &str = "lp";

pub struct Printed(pub Result<String, String>);

pub fn can_submit() -> bool {
    rot_sys::tools::find(SUBMIT_TOOL).is_some()
}

pub fn submit(path: &std::path::Path, pages: &str, copies: u32) -> Printed {
    use rot_sys::cancel::CancelToken;
    use rot_sys::process::Cmd;
    let outcome = Cmd::tool(SUBMIT_TOOL)
        .map_err(|e| format!("{e:#}"))
        .and_then(|cmd| {
            let mut cmd = cmd.arg("-n").arg(copies.max(1).to_string());
            if !pages.trim().is_empty() {
                cmd = cmd.arg("-P").arg(pages.trim());
            }
            cmd.arg(path)
                .capture(&CancelToken::new())
                .map_err(|e| format!("{e:#}"))
        })
        .and_then(|done| {
            if done.success() {
                Ok(done.stdout_str().trim().to_string())
            } else {
                Err(done.describe_failure(SUBMIT_TOOL))
            }
        });
    Printed(outcome)
}

impl Printed {
    pub fn into_report(self) -> Result<String, String> {
        match self.0 {
            Ok(s) if s.is_empty() => Ok("Sent to the printer.".into()),
            Ok(s) => Ok(s),
            Err(e) => Err(format!("Not printed: {e}")),
        }
    }
}
