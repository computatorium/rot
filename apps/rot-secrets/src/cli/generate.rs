use anyhow::{Result, anyhow};
use clap::Args;
use rot_core::cli::emit;
use rot_core::usage;
use rot_vault::generate::{self, Generated, Recipe, default_index, presets_from_config, rating};
use serde::Serialize;

use super::{Ctx, copy_secret};

#[derive(Args)]
pub struct Generate {
    #[arg(long, value_name = "NAME")]
    preset: Option<String>,
    #[arg(short = 'c', long)]
    copy: bool,
}

#[derive(Serialize)]
struct Made {
    password: String,
    bits: f64,
    rating: &'static str,
}

pub fn recipe(ctx: &Ctx, name: Option<&str>) -> Result<Recipe> {
    let presets = presets_from_config(&ctx.config.generator.presets);
    let chosen = match name {
        Some(n) => presets.iter().find(|p| p.name.eq_ignore_ascii_case(n)),
        None => presets.get(default_index(&presets)),
    };
    match chosen {
        Some(p) => Ok(p.recipe.clone()),
        None => {
            let names: Vec<&str> = presets.iter().map(|p| p.name.as_str()).collect();
            usage!("no such preset; the presets are: {}", names.join(", "))
        }
    }
}

pub fn make(ctx: &Ctx, name: Option<&str>) -> Result<Generated> {
    generate::generate(&recipe(ctx, name)?).map_err(|e| anyhow!(e))
}

pub fn run(ctx: &Ctx, a: &Generate) -> Result<()> {
    let made = make(ctx, a.preset.as_deref())?;
    if a.copy {
        return copy_secret(made.secret.expose());
    }
    let out = Made {
        password: made.secret.expose().to_string(),
        bits: made.bits,
        rating: rating(made.bits).1.label(),
    };
    emit(ctx.json(), &out, |m| println!("{}", m.password))
}
