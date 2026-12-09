use rot_desktop::printers::{Found, Overview};

use crate::live::{Feed, Op};
use crate::model::{Group, Item, Kind, Page};

pub const ID: &str = "printers";

fn note(text: &str) -> Vec<Group> {
    vec![Group::new(
        "Printers",
        vec![Item::new(
            "printers.status",
            "Printers",
            Kind::Value(text.into()),
        )],
    )]
}

fn button(id: String, label: String, text: &str, op: Op, extra: Option<(&str, Op)>) -> Item {
    Item::new(
        id,
        label,
        Kind::Do {
            button: text.into(),
            op,
            extra: extra.map(|(t, o)| (t.to_string(), o)),
            enabled: true,
        },
    )
}

fn printer_items(o: &Overview) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for p in &o.printers {
        let mut text = p.state.clone();
        if p.default {
            text.push_str(" \u{b7} default");
        }
        items.push(
            button(
                format!("printers.{}.test", p.name),
                p.name.clone(),
                "Print test page",
                Op::PrinterTest {
                    name: p.name.clone(),
                },
                Some((
                    "Remove",
                    Op::PrinterRemove {
                        name: p.name.clone(),
                    },
                )),
            )
            .describe(text)
            .keywords(["printer", "cups", "print"]),
        );
        if !p.default {
            items.push(button(
                format!("printers.{}.default", p.name),
                format!("{} as the default", p.name),
                "Make default",
                Op::PrinterDefault {
                    name: p.name.clone(),
                },
                None,
            ));
        }
    }
    if items.is_empty() {
        items.push(Item::new(
            "printers.none",
            "Printers",
            Kind::Value("No printers are set up.".into()),
        ));
    }
    items
}

fn up(o: &Overview, found: &[Found]) -> Vec<Group> {
    let mut queue: Vec<Item> = o
        .jobs
        .iter()
        .map(|j| {
            button(
                format!("printers.job.{}", j.id),
                j.id.clone(),
                "Cancel",
                Op::JobCancel { id: j.id.clone() },
                None,
            )
            .describe(format!("{} \u{b7} {} bytes", j.user, j.bytes))
        })
        .collect();
    if queue.is_empty() {
        queue.push(Item::new(
            "printers.queue.none",
            "Queue",
            Kind::Value("Nothing is waiting to print.".into()),
        ));
    }
    let mut add = vec![
        button(
            "printers.scan".into(),
            "Find printers".into(),
            "Search the network",
            Op::PrinterScan,
            None,
        )
        .describe(
            "Looks for printers that need no driver (IPP Everywhere). Needs administrator rights.",
        ),
    ];
    add.extend(found.iter().map(|f| {
        button(
            format!("printers.found.{}", f.uri),
            f.label.clone(),
            "Add",
            Op::PrinterAdd {
                label: f.label.clone(),
                uri: f.uri.clone(),
            },
            None,
        )
        .describe(f.uri.clone())
    }));
    vec![
        Group::new("Printers", printer_items(o)),
        Group::new("Print queue", queue),
        Group::new("Add a printer", add),
    ]
}

pub fn page(feed: &Feed<Overview>, found: &[Found]) -> Page {
    let groups = match feed {
        Feed::Loading => note("Asking CUPS\u{2026}"),
        Feed::Down(e) => note(e),
        Feed::Up(o) => up(o, found),
    };
    Page {
        id: ID,
        title: "Printers",
        keywords: &["print", "cups", "scanner", "queue", "ipp"],
        groups,
    }
}
