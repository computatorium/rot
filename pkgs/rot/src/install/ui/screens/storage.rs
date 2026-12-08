use crate::install::alongside::{self, Space};
use crate::install::app::{Act, App, Field, Screen};
use crate::install::origin::{Origin, Suggested};
use crate::install::probe::Disk;
use crate::install::probe::storage::FreeRegion;
use crate::install::storage::{self, Ids, Mode, StorageChoices};
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;
use crate::install::units::{human_bytes, human_bytes_both};

use super::yes_no;

fn show(p: &Option<String>) -> String {
    p.clone().unwrap_or_else(|| "none".into())
}

fn picked(sug: &Suggested<Option<String>>, cur: &Option<String>) -> Option<Origin> {
    sug.value.as_ref().map(|_| sug.origin_of(cur, show))
}

fn with(item: Item, origin: Option<Origin>) -> Item {
    match origin {
        Some(o) => item.origin(o),
        None => item,
    }
}

fn apple_space(app: &App) -> Option<(Vec<FreeRegion>, u64)> {
    let (d, _) = storage::apple_disk(&app.probe)?;
    let regions = storage::apple_regions(d).ok().filter(|r| !r.is_empty())?;
    Some((regions, d.log_sec()))
}

fn largest(regions: &[FreeRegion]) -> Option<u64> {
    regions.iter().max_by_key(|r| r.sectors()).map(|r| r.start)
}

fn region_origin(regions: &[FreeRegion], chosen: u64) -> Origin {
    let only = regions.len() == 1;
    if Some(chosen) == largest(regions) {
        Origin::detected(if only {
            "the free space the Asahi installer left"
        } else {
            "the largest free space the Asahi installer left"
        })
    } else {
        Origin::Changed("you chose this; the detected value is the largest free space".into())
    }
}

fn space_label(sp: &Space) -> String {
    match &sp.shrink {
        None => format!("Free space on {}: {}", sp.disk, human_bytes(sp.max)),
        Some(sh) => format!(
            "Shrink {} ({}, \"{}\", {}): up to {}",
            sh.part,
            sh.fs.name(),
            sh.label,
            human_bytes(sh.size),
            human_bytes(sp.max)
        ),
    }
}

fn space_help(sp: &Space) -> String {
    match &sp.shrink {
        None => {
            "Rot's partitions are created in this free space. Nothing else on the disk changes."
                .to_string()
        }
        Some(sh) => format!(
            "The {} file system is checked, then shrunk from its end; its files stay where they are. It keeps at least {} ({} used plus {} room to grow). Rot's partitions take the space after it.",
            sh.fs.name(),
            human_bytes(sh.min_keep),
            human_bytes(sh.fs_min),
            human_bytes(sh.min_keep - sh.fs_min)
        ),
    }
}

fn size_origin(app: &App, sp: &Space) -> Origin {
    let st = &app.choices.storage;
    let sug = &app.rec.storage;
    if sug.space.value.as_deref() == Some(sp.id.as_str()) {
        sug.size
            .origin_of(&st.size.trimmed().to_string(), |s| format!("{s} GiB"))
    } else {
        super::plain(
            alongside::gib_text(sp.default),
            &st.size.trimmed().to_string(),
            &sp.reason,
            |s| format!("{s} GiB"),
        )
    }
}

fn alongside_summary(app: &App, v: &mut Vec<Item>) {
    let st = &app.choices.storage;
    let sug = &app.rec.storage;
    let jump = || Act::Jump(Screen::Storage);
    let spaces = alongside::spaces(&app.probe);
    match st
        .space
        .as_deref()
        .and_then(|id| spaces.spaces.iter().find(|s| s.id == id))
    {
        Some(sp) => {
            v.push(with(
                Item::choice("Where", space_label(sp), jump()),
                picked(&sug.space, &st.space),
            ));
            v.push(
                Item::choice("Size for Rot", format!("{} GiB", st.size.trimmed()), jump())
                    .origin(size_origin(app, sp)),
            );
        }
        None => v.push(Item::choice("Where", "choose a space", jump())),
    }
}

pub fn summary(app: &App) -> Vec<Item> {
    let st = &app.choices.storage;
    let sug = &app.rec.storage;
    let p = &app.probe;
    let jump = || Act::Jump(Screen::Storage);
    let part = |label: &str, cur: &Option<String>, s: &Suggested<Option<String>>, extra: &str| {
        with(
            Item::choice(label, format!("{}{extra}", show(cur)), jump()),
            picked(s, cur),
        )
    };
    let mut v = vec![
        Item::choice("Storage", st.mode.name(), jump())
            .origin(sug.mode.origin_of(&st.mode, |m| m.name().to_string())),
    ];
    match st.mode {
        Mode::Alongside => alongside_summary(app, &mut v),
        Mode::Erase => {
            let value = match st.disk.as_deref().and_then(|d| p.storage.disk(d)) {
                Some(d) => d.identity_line(),
                None => show(&st.disk),
            };
            v.push(with(
                Item::choice("Disk", value, jump()),
                picked(&sug.disk, &st.disk),
            ));
        }
        Mode::Prepared | Mode::Recovery => {
            let fmt = if st.mode == Mode::Recovery {
                ""
            } else {
                " (formatted)"
            };
            v.push(part("Root partition", &st.root, &sug.root, fmt));
            if !(st.mode == Mode::Recovery && p.is_apple()) {
                let fmt = if st.mode == Mode::Prepared && st.format_esp {
                    " (formatted)"
                } else {
                    ""
                };
                v.push(part("EFI partition", &st.esp, &sug.esp, fmt));
            }
        }
        Mode::AppleFree => {
            if let Some((regions, ls)) = apple_space(app)
                && let Some(r) = st
                    .region
                    .or(largest(&regions))
                    .and_then(|s| regions.iter().find(|r| r.start == s))
            {
                v.push(
                    Item::choice("Free space", human_bytes_both(r.sectors() * ls), jump())
                        .origin(region_origin(&regions, r.start)),
                );
            }
        }
    }
    if st.mode != Mode::Recovery {
        v.push(
            Item::choice("Encryption", yes_no(&st.encrypt), jump())
                .origin(sug.encrypt.origin_of(&st.encrypt, yes_no)),
        );
    }
    v
}

fn disk_help(d: &Disk) -> String {
    let mut s = storage::DiskIdentity::of(d).lines().join("\n");
    if d.parts.is_empty() {
        s.push_str("\n\nNo partitions.");
    } else {
        s.push_str("\n\nPartitions:");
        for p in &d.parts {
            s.push_str(&format!("\n  {}", p.short()));
        }
    }
    if !d.busy.is_empty() {
        s.push_str(&format!("\n\nIn use: {}", d.busy.join("; ")));
    }
    s
}

fn passphrase_items(app: &App, v: &mut Vec<Item>, twice: bool) {
    let st: &StorageChoices = &app.choices.storage;
    let err = st.passphrase_error(app.root_is_luks());
    v.push(
        Item::field(
            if twice { "Encryption passphrase" } else { "Passphrase of the encrypted partition" },
            "x".repeat(st.passphrase.len()),
            0,
            true,
            if twice { None } else { err.clone() },
            Act::Edit(Field::Passphrase),
        )
        .hint(if twice {
            "You type this at every start before the system boots."
        } else {
            ""
        })
        .help("The passphrase is passed to cryptsetup on standard input only; it is never written to a file or log."),
    );
    if twice {
        v.push(
            Item::field(
                "Repeat the passphrase",
                "x".repeat(st.confirm.len()),
                0,
                true,
                err,
                Act::Edit(Field::PassConfirm),
            )
            .help("Type the passphrase again to make sure it is what you meant."),
        );
        if let Some(w) = st.passphrase_warning() {
            v.push(Item::tone(w, Tone::Warn));
        }
    }
}

/// The disk's partitions before and after, when the plan changes a disk that keeps its data.
pub fn layout_items(plan: &storage::Plan, v: &mut Vec<Item>) {
    if plan.after.is_empty() {
        return;
    }
    for (title, lines) in [("Before", &plan.before), ("After", &plan.after)] {
        v.push(Item::para(format!("{title}:")));
        for l in lines {
            v.push(Item::tone(format!("  {l}"), Tone::Dim));
        }
    }
    v.push(Item::blank());
}

fn alongside_items(app: &App, v: &mut Vec<Item>) {
    let st = &app.choices.storage;
    let sug = &app.rec.storage;
    let spaces = alongside::spaces(&app.probe);
    v.push(Item::heading("Where Rot goes"));
    if spaces.spaces.is_empty() {
        v.push(Item::tone(
            format!(
                "There is no free space of {} or more and no partition that can be shrunk safely.",
                human_bytes(alongside::MIN_TOTAL)
            ),
            Tone::Bad,
        ));
    }
    let mut chosen = None;
    for sp in &spaces.spaces {
        let on = st.space.as_deref() == Some(sp.id.as_str());
        if on {
            chosen = Some(sp);
        }
        v.push(with(
            Item::radio(space_label(sp), on, "", Act::Space(sp.id.clone())).help(space_help(sp)),
            picked(&sug.space, &st.space).filter(|_| on),
        ));
    }
    if let Some(sp) = chosen {
        let error = match alongside::size_for(sp, st.size.trimmed()) {
            Some(b) if b >= alongside::MIN_TOTAL && b <= sp.max => None,
            _ => Some(format!(
                "Between {} and {} GiB.",
                alongside::gib_text(alongside::MIN_TOTAL),
                alongside::gib_text(sp.max)
            )),
        };
        let mut item = Item::field(
            "Size for Rot (GiB)",
            st.size.as_str(),
            st.size.cursor_width(),
            false,
            error.clone(),
            Act::Edit(Field::Size),
        )
        .origin(size_origin(app, sp))
        .help(format!(
            "Rot's boot partition (1 GiB) and root partition together. {} or more leaves room for desktops and updates.",
            human_bytes(alongside::RECOMMENDED_TOTAL)
        ));
        if error.is_none()
            && let Some(b) = alongside::size_for(sp, st.size.trimmed())
            && let Some(kept) = sp.kept(b)
            && let Some(sh) = &sp.shrink
        {
            item = item.hint(format!(
                "{} keeps {} ({} free)",
                sh.part,
                human_bytes(kept),
                human_bytes(kept.saturating_sub(sh.fs_min))
            ));
        }
        v.push(item);
    }
    if !spaces.unusable.is_empty() {
        v.push(Item::blank());
        v.push(Item::para("Not usable:"));
        for u in &spaces.unusable {
            v.push(Item::tone(format!("  {}: {}", u.what, u.why), Tone::Dim));
        }
    }
}

pub fn items(app: &App) -> Vec<Item> {
    let mut v = Vec::new();
    let p = &app.probe;
    let st = &app.choices.storage;
    if app.probing {
        v.push(Item::tone("Reading the disks...", Tone::Dim));
    }
    let sug = &app.rec.storage;
    v.push(Item::heading("How to install"));
    for m in Mode::available(p) {
        let mut item = Item::radio(m.name(), st.mode == m, "", Act::StorageMode(m)).help(m.help());
        if st.mode == m {
            item = item.origin(sug.mode.origin_of(&m, |x| x.name().to_string()));
        }
        v.push(item);
    }
    v.push(Item::blank());
    match st.mode {
        Mode::Alongside => alongside_items(app, &mut v),
        Mode::Erase => {
            v.push(Item::heading("Disk to erase"));
            let disks = storage::erase_candidates(p);
            if disks.is_empty() {
                v.push(Item::tone("No suitable disk was found.", Tone::Bad));
            }
            for d in disks {
                let note = if d.busy.is_empty() {
                    String::new()
                } else {
                    format!("in use: {}", d.busy.join("; "))
                };
                let on = st.disk.as_deref() == Some(d.dev.path.as_str());
                v.push(with(
                    Item::radio(d.identity_line(), on, note, Act::Disk(d.dev.path.clone()))
                        .enabled(d.busy.is_empty())
                        .help(disk_help(d)),
                    picked(&sug.disk, &st.disk).filter(|_| on),
                ));
            }
        }
        Mode::Prepared | Mode::Recovery => {
            if !(st.mode == Mode::Recovery && p.is_apple()) {
                v.push(Item::heading("EFI system partition"));
                let esps = storage::esp_candidates(p);
                if esps.is_empty() {
                    v.push(Item::tone(
                        "No EFI system partition was found. Create one (type EF00, FAT32) with the shell (F2), then read the disks again (r).",
                        Tone::Bad,
                    ));
                }
                for (d, part) in esps {
                    let on = st.esp.as_deref() == Some(part.path.as_str());
                    v.push(with(
                        Item::radio(
                            part.short(),
                            on,
                            format!("on {}", d.identity_line()),
                            Act::Esp(part.path.clone()),
                        )
                        .help(disk_help(d)),
                        picked(&sug.esp, &st.esp).filter(|_| on),
                    ));
                }
                if st.mode == Mode::Prepared {
                    v.push(
                        Item::check("Format the EFI system partition", st.format_esp, "", Act::FormatEsp)
                            .help("Only if it holds nothing else you need, such as another system's boot loader. Unchecked, Rot adds its boot loader next to the existing files."),
                    );
                }
                v.push(Item::blank());
            }
            v.push(Item::heading(if st.mode == Mode::Recovery {
                "Existing root partition"
            } else {
                "Root partition (will be formatted)"
            }));
            let roots = storage::root_candidates(p, st.mode == Mode::Recovery);
            if roots.is_empty() {
                v.push(Item::tone("No suitable partition was found.", Tone::Bad));
            }
            for (d, part) in roots {
                let busy = storage::partition_busy(&p.storage, part);
                let note = if busy.is_empty() {
                    format!("on {}", d.identity_line())
                } else {
                    format!("in use: {}", busy.join("; "))
                };
                let on = st.root.as_deref() == Some(part.path.as_str());
                v.push(with(
                    Item::radio(part.short(), on, note, Act::Root(part.path.clone()))
                        .enabled(busy.is_empty())
                        .help(disk_help(d)),
                    picked(&sug.root, &st.root).filter(|_| on),
                ));
            }
        }
        Mode::AppleFree => {
            v.push(Item::heading("Free space prepared by the Asahi installer"));
            match storage::apple_disk(p) {
                None => v.push(Item::tone(
                    "The EFI system partition created by the Asahi installer was not found on this Mac.",
                    Tone::Bad,
                )),
                Some((d, esp)) => {
                    v.push(Item::pair("Disk", d.identity_line()).help(disk_help(d)));
                    v.push(Item::pair("EFI system partition", format!("{} (reused, not formatted)", esp.short())));
                    match storage::apple_regions(d) {
                        Err(e) => v.push(Item::tone(format!("{e:#}"), Tone::Bad)),
                        Ok(regions) if regions.is_empty() => v.push(Item::tone(
                            "There is no free space between macOS and the recovery container. Shrink macOS with the Asahi installer first.",
                            Tone::Bad,
                        )),
                        Ok(regions) => {
                            let ls = d.log_sec();
                            let pick = st.region.or(largest(&regions));
                            for r in &regions {
                                let chosen = pick == Some(r.start);
                                let mut item = Item::radio(
                                    format!("{} free", human_bytes_both(r.sectors() * ls)),
                                    chosen,
                                    format!("sectors {}-{}", r.start, r.end),
                                    Act::Region(r.start),
                                )
                                .help("Rot creates one partition filling this space. Nothing outside it changes.");
                                if chosen {
                                    item = item.origin(region_origin(&regions, r.start));
                                }
                                v.push(item);
                            }
                        }
                    }
                }
            }
        }
    }

    v.push(Item::blank());
    if st.mode == Mode::Recovery {
        if app.root_is_luks() {
            v.push(Item::heading("Encryption"));
            passphrase_items(app, &mut v, false);
        }
    } else {
        v.push(Item::heading("Encryption"));
        v.push(
            Item::check("Encrypt the root partition (LUKS2)", st.encrypt, "", Act::Encrypt)
                .origin(sug.encrypt.origin_of(&st.encrypt, yes_no))
                .help("Protects your data if the computer is lost or stolen. You type the passphrase at every start."),
        );
        if st.encrypt {
            passphrase_items(app, &mut v, true);
        }
    }

    v.push(Item::blank());
    v.push(Item::heading("What will happen"));
    match storage::plan(st, p, &Ids::preview()) {
        Ok(plan) => {
            layout_items(&plan, &mut v);
            for op in storage::operations(&plan) {
                v.push(Item::para(format!("{} {op}", app.th.bullet())));
            }
            if !plan.kept.is_empty() && plan.after.is_empty() {
                v.push(Item::para("Kept unchanged:"));
                for k in &plan.kept {
                    v.push(Item::tone(format!("  {k}"), Tone::Dim));
                }
            }
            for w in &plan.warnings {
                v.push(Item::tone(w.clone(), Tone::Warn));
            }
        }
        Err(e) => v.push(Item::tone(format!("{e:#}"), Tone::Warn)),
    }
    v.push(Item::button("Read the disks again", Act::Refresh).help(
        "Read disks and partitions again (r), for example after changing partitions in the shell.",
    ));
    v
}
