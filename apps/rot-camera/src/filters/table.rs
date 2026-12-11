use super::point::{Ramp, Tone};
use super::remap::{Mirror, Warp};
use super::stage::Stage;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Colour,
    Mono,
    Retro,
    Distort,
    Mirrors,
}

impl Group {
    pub const ALL: [Group; 5] = [
        Group::Colour,
        Group::Mono,
        Group::Retro,
        Group::Distort,
        Group::Mirrors,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Group::Colour => "Colour and film",
            Group::Mono => "Mono",
            Group::Retro => "Retro screens",
            Group::Distort => "Distortions",
            Group::Mirrors => "Mirrors",
        }
    }
}

#[derive(Debug)]
pub struct Filter {
    pub id: &'static str,
    pub name: &'static str,
    pub group: Group,
    pub adjustable: bool,
    pub stages: &'static [Stage],
}

impl Filter {
    pub fn find(id: &str) -> Option<&'static Filter> {
        FILTERS.iter().find(|f| f.id.eq_ignore_ascii_case(id))
    }
}

const fn tone(t: Tone) -> Stage {
    Stage::Tone(t)
}

const MONO: [f32; 12] = Tone::saturation(0.0);

pub static FILTERS: &[Filter] = &[
    Filter {
        id: "daylight",
        name: "Daylight",
        group: Group::Colour,
        adjustable: true,
        stages: &[tone(Tone {
            matrix: Tone::saturation(1.12),
            contrast: 1.06,
            gain: [1.03, 1.0, 0.95],
            ..Tone::NONE
        })],
    },
    Filter {
        id: "harbour",
        name: "Harbour",
        group: Group::Colour,
        adjustable: true,
        stages: &[tone(Tone {
            matrix: Tone::saturation(1.05),
            contrast: 1.1,
            gamma: 0.95,
            gain: [0.94, 1.0, 1.05],
            lift: [0.0, 0.02, 0.04],
            ..Tone::NONE
        })],
    },
    Filter {
        id: "amber",
        name: "Amber",
        group: Group::Colour,
        adjustable: true,
        stages: &[tone(Tone {
            matrix: Tone::saturation(0.6),
            contrast: 1.05,
            gain: [1.1, 1.0, 0.8],
            lift: [0.03, 0.015, 0.0],
            ..Tone::NONE
        })],
    },
    Filter {
        id: "dusk",
        name: "Dusk",
        group: Group::Colour,
        adjustable: true,
        stages: &[
            tone(Tone {
                matrix: Tone::saturation(1.1),
                gamma: 1.05,
                gain: [1.03, 0.93, 1.07],
                lift: [0.02, 0.0, 0.05],
                ..Tone::NONE
            }),
            Stage::Vignette {
                amount: 0.45,
                reach: 0.35,
            },
        ],
    },
    Filter {
        id: "fade",
        name: "Fade",
        group: Group::Colour,
        adjustable: true,
        stages: &[tone(Tone {
            matrix: Tone::saturation(0.8),
            contrast: 0.85,
            fade: 0.1,
            gain: [1.0, 1.0, 1.02],
            ..Tone::NONE
        })],
    },
    Filter {
        id: "lush",
        name: "Lush",
        group: Group::Colour,
        adjustable: true,
        stages: &[tone(Tone {
            matrix: Tone::saturation(1.5),
            contrast: 1.18,
            ..Tone::NONE
        })],
    },
    Filter {
        id: "cross",
        name: "Cross",
        group: Group::Colour,
        adjustable: true,
        stages: &[tone(Tone {
            matrix: Tone::saturation(1.2),
            contrast: 1.25,
            gain: [1.12, 1.0, 0.88],
            lift: [-0.02, 0.02, 0.08],
            ..Tone::NONE
        })],
    },
    Filter {
        id: "crisp",
        name: "Crisp",
        group: Group::Colour,
        adjustable: true,
        stages: &[
            Stage::Sharpen(1.4),
            tone(Tone {
                matrix: Tone::saturation(1.1),
                contrast: 1.08,
                ..Tone::NONE
            }),
        ],
    },
    Filter {
        id: "ash",
        name: "Ash",
        group: Group::Mono,
        adjustable: true,
        stages: &[tone(Tone {
            matrix: MONO,
            ..Tone::NONE
        })],
    },
    Filter {
        id: "slate",
        name: "Slate",
        group: Group::Mono,
        adjustable: true,
        stages: &[tone(Tone {
            matrix: MONO,
            contrast: 1.5,
            ..Tone::NONE
        })],
    },
    Filter {
        id: "chalk",
        name: "Chalk",
        group: Group::Mono,
        adjustable: true,
        stages: &[tone(Tone {
            matrix: MONO,
            contrast: 0.9,
            brightness: 0.12,
            fade: 0.05,
            ..Tone::NONE
        })],
    },
    Filter {
        id: "coal",
        name: "Coal",
        group: Group::Mono,
        adjustable: true,
        stages: &[
            tone(Tone {
                matrix: MONO,
                contrast: 1.6,
                gamma: 1.15,
                ..Tone::NONE
            }),
            Stage::Vignette {
                amount: 0.7,
                reach: 0.35,
            },
            Stage::Grain(0.35),
        ],
    },
    Filter {
        id: "stencil",
        name: "Stencil",
        group: Group::Mono,
        adjustable: true,
        stages: &[Stage::Blur(0.002), Stage::Threshold(0.48)],
    },
    Filter {
        id: "ink",
        name: "Ink",
        group: Group::Mono,
        adjustable: true,
        stages: &[Stage::Edge {
            keep: 0.0,
            ink: true,
            gain: 2.0,
        }],
    },
    Filter {
        id: "plum",
        name: "Plum",
        group: Group::Mono,
        adjustable: true,
        stages: &[Stage::Ramp(Ramp {
            dark: [24, 10, 40],
            mid: [150, 60, 130],
            light: [250, 220, 240],
        })],
    },
    Filter {
        id: "cobalt",
        name: "Cobalt",
        group: Group::Mono,
        adjustable: true,
        stages: &[Stage::Ramp(Ramp {
            dark: [4, 10, 40],
            mid: [30, 70, 190],
            light: [220, 235, 255],
        })],
    },
    Filter {
        id: "tube",
        name: "Tube",
        group: Group::Retro,
        adjustable: true,
        stages: &[
            Stage::Blur(0.003),
            Stage::Chroma(0.004),
            tone(Tone {
                matrix: Tone::saturation(1.1),
                ..Tone::NONE
            }),
            Stage::Scanlines {
                lines: 160.0,
                dim: 0.45,
            },
            Stage::Vignette {
                amount: 0.5,
                reach: 0.3,
            },
        ],
    },
    Filter {
        id: "pocket",
        name: "Pocket",
        group: Group::Retro,
        adjustable: true,
        stages: &[
            Stage::Pixelate(120.0),
            tone(Tone {
                matrix: MONO,
                contrast: 1.2,
                ..Tone::NONE
            }),
            Stage::Dither { levels: 4, cell: 2 },
            Stage::Ramp(Ramp {
                dark: [20, 18, 36],
                mid: [120, 70, 110],
                light: [244, 214, 150],
            }),
        ],
    },
    Filter {
        id: "mosaic",
        name: "Mosaic",
        group: Group::Retro,
        adjustable: true,
        stages: &[Stage::Pixelate(40.0)],
    },
    Filter {
        id: "dots",
        name: "Dots",
        group: Group::Retro,
        adjustable: true,
        stages: &[
            tone(Tone {
                matrix: MONO,
                contrast: 1.3,
                ..Tone::NONE
            }),
            Stage::Halftone {
                cells: 70.0,
                colour: false,
            },
        ],
    },
    Filter {
        id: "press",
        name: "Press",
        group: Group::Retro,
        adjustable: true,
        stages: &[Stage::Halftone {
            cells: 90.0,
            colour: true,
        }],
    },
    Filter {
        id: "glyphs",
        name: "Glyphs",
        group: Group::Retro,
        adjustable: true,
        stages: &[Stage::Ascii {
            cols: 110.0,
            colour: true,
        }],
    },
    Filter {
        id: "embers",
        name: "Embers",
        group: Group::Retro,
        adjustable: true,
        stages: &[
            tone(Tone {
                contrast: 1.15,
                ..Tone::NONE
            }),
            Stage::Ramp(Ramp {
                dark: [10, 0, 60],
                mid: [220, 60, 40],
                light: [255, 240, 140],
            }),
        ],
    },
    Filter {
        id: "glitch",
        name: "Glitch",
        group: Group::Retro,
        adjustable: true,
        stages: &[
            Stage::Chroma(0.02),
            Stage::Posterise(6),
            Stage::Scanlines {
                lines: 90.0,
                dim: 0.3,
            },
            Stage::Grain(0.2),
        ],
    },
    Filter {
        id: "puff",
        name: "Puff",
        group: Group::Distort,
        adjustable: true,
        stages: &[Stage::Warp(Warp::Bulge, 0.7)],
    },
    Filter {
        id: "cinch",
        name: "Cinch",
        group: Group::Distort,
        adjustable: true,
        stages: &[Stage::Warp(Warp::Pinch, 0.8)],
    },
    Filter {
        id: "swirl",
        name: "Swirl",
        group: Group::Distort,
        adjustable: true,
        stages: &[Stage::Warp(Warp::Twirl, 1.0)],
    },
    Filter {
        id: "taffy",
        name: "Taffy",
        group: Group::Distort,
        adjustable: true,
        stages: &[Stage::Warp(Warp::Stretch, 0.8)],
    },
    Filter {
        id: "pond",
        name: "Pond",
        group: Group::Distort,
        adjustable: true,
        stages: &[Stage::Warp(Warp::Ripple, 1.0)],
    },
    Filter {
        id: "lens",
        name: "Lens",
        group: Group::Distort,
        adjustable: true,
        stages: &[Stage::Warp(Warp::Fisheye, 1.0)],
    },
    Filter {
        id: "shiver",
        name: "Shiver",
        group: Group::Distort,
        adjustable: true,
        stages: &[Stage::Chroma(0.03), Stage::Blur(0.002)],
    },
    Filter {
        id: "fold",
        name: "Fold",
        group: Group::Mirrors,
        adjustable: false,
        stages: &[Stage::Mirror(Mirror::LeftToRight)],
    },
    Filter {
        id: "twin",
        name: "Twin",
        group: Group::Mirrors,
        adjustable: false,
        stages: &[Stage::Mirror(Mirror::RightToLeft)],
    },
    Filter {
        id: "drop",
        name: "Drop",
        group: Group::Mirrors,
        adjustable: false,
        stages: &[Stage::Mirror(Mirror::TopToBottom)],
    },
    Filter {
        id: "quad",
        name: "Quad",
        group: Group::Mirrors,
        adjustable: false,
        stages: &[Stage::Mirror(Mirror::Quad)],
    },
    Filter {
        id: "prism",
        name: "Prism",
        group: Group::Mirrors,
        adjustable: false,
        stages: &[Stage::Kaleido(6)],
    },
    Filter {
        id: "star",
        name: "Star",
        group: Group::Mirrors,
        adjustable: false,
        stages: &[Stage::Kaleido(8)],
    },
];
