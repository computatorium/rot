//! Ordered commands that carry out a plan. Pure: generating steps runs nothing.
//!
//! Order: check and shrink a file system before its partition; partition;
//! wait for udev; format; encrypt; create the root file system; create
//! subvolumes; mount; create the swap file. Every step has a recovery note for
//! the case where it fails.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use rot_sys::process::{Cmd, Elevation, shell_quote};
use rot_sys::secret::Secret;
use serde::{Deserialize, Serialize};

use crate::inspect::ShrinkFs;
use crate::plan::{Format, NewPartition, Plan};
use crate::request::Filesystem;
use crate::units::MIB;

/// What a step reads on stdin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "text", rename_all = "kebab-case")]
pub enum StepInput {
    None,
    /// Non-secret text (an sfdisk script, a confirmation answer).
    Text(String),
    /// The encryption passphrase, supplied by the executor.
    Passphrase,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub label: String,
    /// Program name, resolved to an absolute path at execution.
    pub program: String,
    pub args: Vec<String>,
    pub input: StepInput,
    /// What state the system is in if this step fails, and what to do.
    pub recovery: String,
}

impl Step {
    fn new(
        label: impl Into<String>,
        program: &str,
        args: &[&str],
        recovery: impl Into<String>,
    ) -> Step {
        Step {
            label: label.into(),
            program: program.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            input: StepInput::None,
            recovery: recovery.into(),
        }
    }

    fn input(mut self, i: StepInput) -> Step {
        self.input = i;
        self
    }

    /// Loggable command line (never contains a secret).
    pub fn display(&self) -> String {
        let mut s = std::iter::once(self.program.clone())
            .chain(self.args.iter().map(|a| shell_quote(a)))
            .collect::<Vec<_>>()
            .join(" ");
        match &self.input {
            StepInput::None => {}
            StepInput::Text(_) => s.push_str("  (script on standard input)"),
            StepInput::Passphrase => s.push_str("  (passphrase on standard input)"),
        }
        s
    }

    /// The command to run. `resolve` maps a program name to its absolute path.
    pub fn to_cmd(
        &self,
        resolve: &dyn Fn(&str) -> Option<PathBuf>,
        elevation: Elevation,
        passphrase: Option<&Secret>,
    ) -> Result<Cmd> {
        let path = resolve(&self.program)
            .with_context(|| format!("required program `{}` was not found", self.program))?;
        let mut cmd = Cmd::path(path).args(&self.args).elevate(elevation);
        match &self.input {
            StepInput::None => {}
            StepInput::Text(t) => cmd = cmd.stdin_bytes(t.as_bytes().to_vec()),
            StepInput::Passphrase => match passphrase {
                Some(p) if !p.is_empty() => cmd = cmd.stdin_secret(p.clone()),
                _ => bail!("{} needs the encryption passphrase", self.label),
            },
        }
        Ok(cmd)
    }
}

fn sfdisk_line(p: &NewPartition) -> String {
    format!(
        "start={}, size={}, type={}, uuid={}, name=\"{}\"\n",
        p.start,
        p.sectors,
        p.type_guid.to_ascii_uppercase(),
        p.partuuid.to_ascii_uppercase(),
        p.name
    )
}

fn mkfs(f: &Format, device: &str, recovery: &str) -> Step {
    let label = format!("Create the {} file system on {device}", f.fstype);
    match f.fstype.as_str() {
        "vfat" => {
            let volid = f.uuid.replace('-', "");
            Step::new(
                label,
                "mkfs.vfat",
                &["-F", "32", "-n", &f.label, "-i", &volid, device],
                recovery,
            )
        }
        "ext4" => Step::new(
            label,
            "mkfs.ext4",
            &["-F", "-U", &f.uuid, "-L", &f.label, device],
            recovery,
        ),
        "btrfs" => Step::new(
            label,
            "mkfs.btrfs",
            &["-f", "-U", &f.uuid, "-L", &f.label, device],
            recovery,
        ),
        _ => {
            let uuid = format!("uuid={}", f.uuid);
            Step::new(
                label,
                "mkfs.xfs",
                &["-f", "-m", &uuid, "-L", &f.label, device],
                recovery,
            )
        }
    }
}

/// The ordered steps for a plan.
pub fn steps(plan: &Plan) -> Vec<Step> {
    let mut v = Vec::new();
    let target = plan.request.target.as_str();
    let after_table = format!(
        "The disk layout has already changed, so the reviewed plan no longer applies. Unmount anything under {target} (umount -R {target}){}, read the disks again and make a new plan; partitions Rot created can be reused or removed.",
        if plan.luks.is_some() {
            ", close the encrypted volume (cryptsetup close cryptroot)"
        } else {
            ""
        }
    );

    if let Some(s) = &plan.shrink {
        let dev = crate::plan::by_partuuid(&s.partuuid);
        let bytes = s.new_bytes.to_string();
        match s.fs {
            ShrinkFs::Ntfs => {
                v.push(Step::new(
                    format!("Check that the NTFS file system on {} can shrink to {bytes} bytes", s.path),
                    "ntfsresize",
                    &["--no-action", "--no-progress-bar", "--size", &bytes, &dev],
                    "Nothing was changed. Start Windows, run chkdsk, shut it down fully and try again.",
                ));
                v.push(
                    Step::new(
                        format!("Shrink the NTFS file system on {}", s.path),
                        "ntfsresize",
                        &["--no-progress-bar", "--size", &bytes, &dev],
                        format!("The partition table is unchanged, but the NTFS file system on {} may be partly resized. Do not write to it from Linux; start Windows (it checks the disk) or run `ntfsresize --info {}` before trying again.", s.path, s.path),
                    )
                    .input(StepInput::Text("y\n".into())),
                );
            }
            ShrinkFs::Ext4 => {
                v.push(Step::new(
                    format!("Check the ext4 file system on {}", s.path),
                    "e2fsck",
                    &["-f", "-p", &dev],
                    format!("Nothing was resized. Run `e2fsck -f {}` to see and repair the problem, then try again.", s.path),
                ));
                let k = format!("{}K", s.new_bytes / 1024);
                v.push(Step::new(
                    format!("Shrink the ext4 file system on {}", s.path),
                    "resize2fs",
                    &[&dev, &k],
                    format!("The partition table is unchanged, but the file system on {} may be partly resized. Run `e2fsck -f {}` before using it or trying again.", s.path, s.path),
                ));
            }
        }
        let partn = s.partn.to_string();
        v.push(
            Step::new(
                format!("End partition {} of {} at its new size", s.partn, s.disk),
                "sfdisk",
                &["--lock", "-N", &partn, &s.disk],
                format!("The file system on {} already fits the new size; the partition may still have its old size, which is harmless. Retrying this step is safe; nothing else was changed.", s.path),
            )
            .input(StepInput::Text(format!("start={}, size={}\n", s.start, s.new_sectors))),
        );
    }

    if let Some(t) = &plan.table {
        let parts: Vec<&NewPartition> = plan
            .new_partitions
            .iter()
            .filter(|p| p.disk == t.disk)
            .collect();
        match &t.new_label {
            Some(guid) => {
                v.push(Step::new(
                    format!("Erase the partition table signatures on {}", t.disk),
                    "wipefs",
                    &["--all", &t.disk],
                    format!("Old partition-table signatures on {} may be partly erased; the data in the old partitions is still there until overwritten. To install, try again; to recover the old layout, use testdisk.", t.disk),
                ));
                let mut script = format!(
                    "label: gpt\nlabel-id: {}\nunit: sectors\n\n",
                    guid.to_ascii_uppercase()
                );
                for p in &parts {
                    script.push_str(&sfdisk_line(p));
                }
                v.push(
                    Step::new(
                        format!("Create a new GPT partition table on {}", t.disk),
                        "sfdisk",
                        &[
                            "--lock",
                            "--wipe",
                            "always",
                            "--wipe-partitions",
                            "always",
                            &t.disk,
                        ],
                        format!(
                            "{} may have no valid partition table. Trying again is safe.",
                            t.disk
                        ),
                    )
                    .input(StepInput::Text(script)),
                );
            }
            None => {
                let script: String = parts.iter().map(|p| sfdisk_line(p)).collect();
                v.push(
                    Step::new(
                        format!("Add Rot's partitions to {}", t.disk),
                        "sfdisk",
                        &["--lock", "--append", "--wipe-partitions", "always", &t.disk],
                        format!("Existing partitions on {} were not moved. Check the table with `sfdisk --dump {}`; remove any partially added Rot partition before trying again.", t.disk, t.disk),
                    )
                    .input(StepInput::Text(script)),
                );
            }
        }
        v.push(Step::new(
            "Wait for the new partitions to appear",
            "udevadm",
            &["settle", "--timeout=30"],
            after_table.clone(),
        ));
    }

    for vol in &plan.volumes {
        let Some(f) = &vol.format else { continue };
        if !vol.created {
            v.push(Step::new(
                format!("Erase old signatures on the {} partition", vol.role.id()),
                "wipefs",
                &["--all", &vol.device],
                after_table.clone(),
            ));
        }
        v.push(mkfs(f, &vol.device, &after_table));
    }

    let root_created = plan
        .volume(crate::plan::Role::Root)
        .is_some_and(|r| r.created);
    let root_part = plan
        .volume(crate::plan::Role::Root)
        .map(|r| r.device.clone())
        .unwrap_or_default();
    if !root_created {
        v.push(Step::new(
            "Erase old signatures on the root partition",
            "wipefs",
            &["--all", &root_part],
            after_table.clone(),
        ));
    }
    if let Some(l) = &plan.luks {
        v.push(
            Step::new(
                "Encrypt the root partition (LUKS2)",
                "cryptsetup",
                &[
                    "luksFormat",
                    "--batch-mode",
                    "--type",
                    "luks2",
                    "--uuid",
                    &l.uuid,
                    "--key-file=-",
                    &l.device,
                ],
                after_table.clone(),
            )
            .input(StepInput::Passphrase),
        );
        v.push(
            Step::new(
                "Open the encrypted root partition",
                "cryptsetup",
                &[
                    "open",
                    "--type",
                    "luks2",
                    "--key-file=-",
                    &l.device,
                    &l.mapper,
                ],
                after_table.clone(),
            )
            .input(StepInput::Passphrase),
        );
    }
    v.push(mkfs(&plan.root_format, &plan.root_device, &after_table));

    v.push(Step::new(
        format!("Create the target directory {target}"),
        "mkdir",
        &["-p", target],
        after_table.clone(),
    ));
    if !plan.subvolumes.is_empty() {
        v.push(Step::new(
            "Mount the btrfs top level to create subvolumes",
            "mount",
            &["-t", "btrfs", "-o", "subvolid=5", &plan.root_device, target],
            after_table.clone(),
        ));
        for s in &plan.subvolumes {
            let path = format!("{target}/{}", s.name);
            v.push(Step::new(
                format!("Create the btrfs subvolume {}", s.name),
                "btrfs",
                &["subvolume", "create", &path],
                after_table.clone(),
            ));
        }
        v.push(Step::new(
            "Unmount the btrfs top level",
            "umount",
            &[target],
            after_table.clone(),
        ));
    }

    for m in &plan.mounts {
        if m.target != target {
            v.push(Step::new(
                format!("Create the mount point {}", m.target),
                "mkdir",
                &["-p", &m.target],
                after_table.clone(),
            ));
        }
        let opts = m.options.join(",");
        let mut args: Vec<&str> = vec!["-t", &m.fstype];
        if !opts.is_empty() {
            args.extend(["-o", opts.as_str()]);
        }
        args.extend([m.source.as_str(), m.target.as_str()]);
        v.push(Step::new(
            format!("Mount {} at {}", m.source, m.target),
            "mount",
            &args,
            after_table.clone(),
        ));
    }

    if let Some(sf) = &plan.swapfile {
        let path = format!("{target}{}", sf.path);
        let size = format!("{}M", sf.bytes / MIB);
        let step = if plan.request.filesystem == Filesystem::Btrfs {
            Step::new(
                "Create the swap file",
                "btrfs",
                &["filesystem", "mkswapfile", "--size", &size, &path],
                after_table.clone(),
            )
        } else {
            Step::new(
                "Create the swap file",
                "mkswap",
                &["--file", "--size", &size, &path],
                after_table.clone(),
            )
        };
        v.push(step);
    }
    v
}
