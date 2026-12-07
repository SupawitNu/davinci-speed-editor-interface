pub mod cli;
mod control;
mod device_loop;
mod filmcraft;
#[cfg(windows)]
pub mod gui;
mod routing;
#[cfg(windows)]
mod shortcuts;
mod speed_editor;

use routing::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Applied,
    Skipped,
}
