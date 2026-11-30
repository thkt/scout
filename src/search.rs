//! Search orchestration: multi-source research and report formatting.

pub(crate) mod engine;

#[derive(clap::ValueEnum, Clone, Copy)]
pub(crate) enum Lang {
    Ja,
    En,
    Auto,
}
