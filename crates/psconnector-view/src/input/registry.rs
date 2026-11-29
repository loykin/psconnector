//! The controller drivers there are, and starting them.

use std::sync::Arc;

use super::drivers::{dualsense, generic};
use super::{AllOutputs, ControllerDriver, DriverContext, NoPad, PadOutput};

/// Every driver, in the order they start.
const DRIVERS: &[&dyn ControllerDriver] = &[&generic::Driver, &dualsense::Driver];

/// Starts every driver for the whole program; returns where the console's output for the pads goes.
pub(crate) fn start(ctx: &DriverContext) -> Arc<dyn PadOutput> {
    let mut outputs: Vec<Arc<dyn PadOutput>> = DRIVERS
        .iter()
        .filter_map(|d| {
            log::debug!("controller driver: {}", d.name());
            d.start(ctx)
        })
        .collect();
    match outputs.len() {
        0 => Arc::new(NoPad),
        1 => outputs.remove(0),
        _ => Arc::new(AllOutputs(outputs)),
    }
}
