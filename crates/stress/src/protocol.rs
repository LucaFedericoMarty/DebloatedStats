//! Messages between the app and the worker: one JSON value per line.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToWorker {
    /// All temperatures were just read and are safe.
    Heartbeat,
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromWorker {
    /// The worker runs, but there is no load before the first heartbeat.
    Ready,
    /// Blocks of work finished and checked so far.
    Progress { blocks: u64 },
    /// A result was wrong.
    CalcError { detail: String },
    /// The graphics driver gave up on the device.
    DeviceLost,
    /// The test could not be set up.
    Failed { detail: String },
    /// The workload stopped when it was told to, and all it did was checked. Only
    /// used inside the worker.
    Checked,
    /// The workload did not answer when it was told to stop.
    Unresponsive,
    /// No heartbeat arrived in time, so the worker stopped by itself.
    HeartbeatLost,
    /// Stopped on request or because the time was up.
    Done,
}
