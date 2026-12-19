//! The binary `gpu_metrics` table of the amdgpu driver.
//!
//! Layouts come from `drivers/gpu/drm/amd/include/kgd_pp_interface.h`, and the
//! throttle bits from `pm/swsmu/inc/amdgpu_smu.h`, in the Linux source.

/// Throttle reasons caused by heat: `SMU_THROTTLER_TEMP_GPU_BIT` (32) up to
/// `SMU_THROTTLER_PROCHOT_GFX_BIT` (47). Lower bits are power and current
/// limits, which are normal under load.
const HEAT: u64 = 0xFFFF << 32;

/// Whether heat is slowing the GPU down right now. `None` if the table has an
/// unknown format or the hardware does not fill the field in.
pub fn throttled_by_heat(table: &[u8]) -> Option<bool> {
    // Header: u16 size, u8 format revision, u8 content revision.
    let size = u16::from_le_bytes(table.get(..2)?.try_into().ok()?);
    let revision = (*table.get(2)?, *table.get(3)?);
    if revision != (1, 3) || usize::from(size) != 120 {
        return None;
    }
    let status = u64::from_le_bytes(table.get(112..120)?.try_into().ok()?);
    (status != u64::MAX).then_some(status & HEAT != 0)
}
