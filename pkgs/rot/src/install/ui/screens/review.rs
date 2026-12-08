use crate::install::app::{Act, App};
use crate::install::preflight::store_display_name;
use crate::install::storage;
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;

pub fn items(app: &App) -> Vec<Item> {
    let mut v = Vec::new();
    let Some(pre) = &app.preflight else {
        v.push(Item::tone("No plan has been prepared yet.", Tone::Dim));
        v.push(Item::button("Back to the summary", Act::Back));
        return v;
    };
    let b = app.th.bullet();
    let plan = &pre.plan;
    if app.dry_run {
        v.push(Item::tone(
            "Dry run: this is the complete plan. Nothing will be written.",
            Tone::Accent,
        ));
        v.push(Item::blank());
    }

    if let Some(plan) = plan {
        v.push(Item::heading("Disks"));
        for d in &plan.disks {
            for l in d.lines() {
                v.push(Item::para(l));
            }
            v.push(Item::blank());
        }
        super::storage::layout_items(plan, &mut v);

        v.push(Item::heading("Changes"));
        for op in storage::operations(plan) {
            v.push(Item::para(format!("{b} {op}")));
        }
        if !plan.kept.is_empty() && plan.after.is_empty() {
            v.push(Item::para("These partitions are not touched:"));
            for k in &plan.kept {
                v.push(Item::tone(format!("  {k}"), Tone::Dim));
            }
        }
        for w in &plan.warnings {
            v.push(Item::tone(w.clone(), Tone::Warn));
        }
        v.push(Item::blank());
    } else {
        v.push(Item::heading("Changes"));
        v.push(Item::para(format!(
            "{b} Write the settings to /etc/nixos (a hostname, user, language, desktop and appearance of your choice)."
        )));
        if pre.apply {
            v.push(Item::para(format!(
                "{b} Build the new configuration and switch to it; the graphical session starts afterwards."
            )));
        } else {
            v.push(Item::para(format!(
                "{b} Create your user account and keep this system's current configuration; `rot apply` applies the saved settings once there is a network."
            )));
        }
        v.push(Item::blank());
    }

    v.push(Item::heading("Commands"));
    for c in &pre.commands {
        v.push(Item::tone(c.clone(), Tone::Dim));
    }

    v.push(Item::blank());
    v.push(Item::heading("System configuration"));
    v.push(Item::pair(
        "Installs",
        format!("{}#{}", pre.deploy.flake, pre.deploy.attr),
    ));
    if let Some(host) = &pre.host {
        v.push(Item::para(format!(
            "These files are written to /etc/nixos; you can read them now in {} (F2 opens a shell):",
            pre.host_dir.display()
        )));
        for (name, _) in &host.files {
            v.push(Item::para(format!("  {b} {name}")));
        }
        if let Some((_, rot)) = host.files.iter().find(|(n, _)| n == "rot.json") {
            v.push(Item::para(
                "rot.json (your explicit choices; `rot set` and `rot group` change them later):",
            ));
            for l in rot.lines() {
                v.push(Item::tone(format!("    {l}"), Tone::Dim));
            }
        }
    }
    if let Some(src) = &pre.deploy.copy_from {
        v.push(Item::para(format!(
            "{} is copied to /mnt/etc/nixos.",
            src.display()
        )));
    }

    v.push(Item::blank());
    v.push(Item::heading("Downloads and builds"));
    match &pre.dry {
        None => v.push(Item::tone(
            "Checked during installation, after the existing system is mounted.",
            Tone::Dim,
        )),
        Some(d) => {
            if d.fetch.is_empty() {
                v.push(Item::para("Nothing needs to be downloaded."));
            } else {
                v.push(Item::para(format!(
                    "{} store paths will be downloaded{}.",
                    d.fetch.len(),
                    d.fetch_size
                        .as_deref()
                        .map(|s| format!(" ({s})"))
                        .unwrap_or_default()
                )));
            }
            if d.build.is_empty() {
                v.push(Item::para("Nothing needs to be built."));
            } else {
                v.push(Item::para(format!(
                    "{} items will be assembled locally ({} of them compiled from source).",
                    d.build.len(),
                    d.heavy.len()
                )));
            }
            if !d.heavy.is_empty() {
                v.push(Item::para("Compiled from source:"));
                for h in &d.heavy {
                    v.push(Item::tone(format!("  {b} {h}"), Tone::Warn));
                }
            }
            let others: Vec<String> = d
                .build
                .iter()
                .map(|p| store_display_name(p))
                .filter(|n| !d.heavy.contains(n))
                .collect();
            if !others.is_empty() {
                v.push(Item::tone(
                    format!("Assembled: {}", others.join(", ")),
                    Tone::Dim,
                ));
            }
        }
    }
    for n in &pre.notes {
        v.push(Item::tone(n.clone(), Tone::Dim));
    }

    if !pre.acks.is_empty() {
        v.push(Item::blank());
        v.push(Item::heading("Please confirm"));
        for (i, a) in pre.acks.iter().enumerate() {
            v.push(
                Item::check(a.clone(), app.acks.get(i).copied().unwrap_or(false), "", Act::Ack(i))
                    .help("Tick this to confirm you understand; installation starts only when every statement is ticked."),
            );
        }
    }

    v.push(Item::blank());
    if app.dry_run {
        v.push(
            Item::button("Finish the dry run", Act::FinishDryRun)
                .help("Quit without writing anything."),
        );
    } else {
        let ready = app.acks.iter().all(|a| *a);
        v.push(
            Item::button(
                if plan.as_ref().is_some_and(|p| p.destructive()) {
                    "Install (writes to disk)"
                } else {
                    "Install"
                },
                Act::Install,
            )
            .enabled(ready)
            .help("Asks for a final confirmation, then performs the steps above in order."),
        );
    }
    v.push(
        Item::button("Back to the summary", Act::Back)
            .help("Change something; the plan is prepared again."),
    );
    v
}
