mod app;
mod browser;
mod config;
mod engine;
mod finance;
mod highlight;
mod keypad;
mod num;
mod rates;
mod store;
mod syntax;
mod units;

use std::process::ExitCode;

use anyhow::{Result, anyhow};
use rot_ui::WindowSpec;
use rot_ui::standard;

pub const USAGE: &str = "\
Usage: rot-calculate [EXPRESSION...] [--preferences [KEY]]

A calculator. Every line of the sheet is an expression that is worked out as
you type, with the answer shown at the right of the line. With an expression
on the command line the answer is printed and the program exits.

Syntax:
  2 + 3 * 4, 2^10, 7 mod 3, 5!, 20% of x is x * 20%, 100 + 10% = 110
  pi, e, tau, phi, ans (the previous result), c, g0, NA, kboltz, R, G
  x = 5 km        a variable        f(x, y) = x^2 + y   a function
  5 km -> mi      convert units     3 h + 20 min -> s   sums keep units
  20 degC -> degF temperatures      100 USD -> EUR      currencies
  0xFF, 0b1010, 0o17     other bases      255 -> hex, bin, oct, dec
  & | xor ~ << >>        bitwise (word size and signedness are set in View)
  if(a > b, a, b)        comparisons give 1 or 0
  # a comment

Functions: sin cos tan asin acos atan atan2 sinh cosh tanh sqrt cbrt root ln
log log2 logb exp abs sign floor ceil round trunc frac min max sum avg prod
gcd lcm ncr npr hypot mod rol ror popcount. Financial: pmt pv fv nper rate
npv irr sln syd ddb effect nominal.

Exchange rates come from the European Central Bank and are only downloaded
when you choose Tools > Update Exchange Rates. They are cached and the date
of the rates is shown in the status bar.

Keys: Ctrl+K keypad, Ctrl+H history, Ctrl+1 to Ctrl+4 modes, Ctrl+Space
complete a name, Ctrl+Shift+C copy the result, Ctrl+D duplicate a line,
Ctrl+Shift+R update the exchange rates (all rebindable in Preferences).";

fn cli(expr: &str) -> Result<String> {
    let calc = config::Calc::default();
    let mode = config::Mode::Basic;
    let rates = rates::Rates::load();
    let mut e = engine::Engine::new(calc.opts(mode), calc.precision(), rates.as_ref())
        .map_err(|e| anyhow!(e))?;
    match e.run(expr) {
        engine::Outcome::Value(a) => e.show(&a).map_err(|e| anyhow!(e)),
        engine::Outcome::Error(m) => Err(anyhow!(m)),
        engine::Outcome::Defined(l) => Ok(l),
        engine::Outcome::Empty => Ok(String::new()),
    }
}

fn main() -> ExitCode {
    let argv = standard::argv(std::env::args_os().skip(1));
    let words = argv.text();
    if words.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if let Some(bad) = words.iter().find(|a| {
        a.starts_with("--")
            || (a.starts_with('-') && a.chars().nth(1).is_some_and(char::is_alphabetic))
    }) {
        eprintln!("rot-calculate: unknown option {bad:?}\n\n{USAGE}");
        return ExitCode::from(2);
    }
    if !words.is_empty() {
        return match cli(&words.join(" ")) {
            Ok(s) => {
                println!("{s}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("rot-calculate: {e:#}");
                ExitCode::FAILURE
            }
        };
    }
    match run(argv.preferences) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rot-calculate: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(preferences: Option<Option<String>>) -> Result<()> {
    let read = standard::Config::<config::Config>::start(config::SCHEMA, &[])?;
    rot_ui::set_icon_resolver(|name, px| rot_desktop::icons::lookup(name, px, 1));
    rot_ui::check_display()?;
    rot_ui::run(read, |ui, loaded, component| {
        (
            WindowSpec::toplevel("Calculate", "org.rot.Calculate", 760, 560),
            app::Calculator::build(ui, loaded, component, preferences),
        )
    })?;
    Ok(())
}
