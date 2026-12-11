#![forbid(unsafe_code)]
pub mod config;
pub mod engine;
pub mod finance;
pub mod num;
pub mod rates;
pub mod syntax;
pub mod units;

use rot_core::schema::Schema;

pub struct Evaluator {
    engine: engine::Engine,
}

impl Evaluator {
    pub fn from_user() -> Option<Evaluator> {
        let schema = Schema::parse(config::SCHEMA).ok()?;
        let loaded: rot_core::config::Loaded<config::Config> =
            rot_core::config::load_component(&schema, &[]);
        let calc = loaded.value.calc;
        let rates = rates::Rates::load();
        let engine = engine::Engine::new(
            calc.opts(config::Mode::Basic),
            calc.precision(),
            rates.as_ref(),
        )
        .ok()?;
        Some(Evaluator { engine })
    }

    pub fn answer(&mut self, line: &str) -> Option<String> {
        match self.engine.run(line) {
            engine::Outcome::Value(a) => self.engine.show(&a).ok(),
            engine::Outcome::Defined(_) | engine::Outcome::Empty | engine::Outcome::Error(_) => {
                None
            }
        }
    }
}
