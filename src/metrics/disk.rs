//! Disk usage of the main volume "/".
//! Uses NSURL's "available capacity for important usage", which counts
//! purgeable space as free — the same number Finder and Storage settings show.

use objc2_foundation::{
    NSArray, NSNumber, NSString, NSURLVolumeAvailableCapacityForImportantUsageKey,
    NSURLVolumeTotalCapacityKey, NSURL,
};

#[derive(Debug, Clone, Copy)]
pub struct DiskSample {
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_pct: f64,
}

pub fn read() -> Option<DiskSample> {
    let url = NSURL::fileURLWithPath(&NSString::from_str("/"));
    let (k_total, k_free) = unsafe {
        (NSURLVolumeTotalCapacityKey, NSURLVolumeAvailableCapacityForImportantUsageKey)
    };
    let keys = NSArray::from_slice(&[k_total, k_free]);
    let values = url
        .resourceValuesForKeys_error(&keys)
        .map_err(|e| log::warn!("disk resource values failed: {e:?}"))
        .ok()?;

    let num = |key| -> Option<u64> {
        let obj = values.objectForKey(key)?;
        let n = obj.downcast_ref::<NSNumber>()?;
        Some(n.longLongValue().max(0) as u64)
    };
    let total_bytes = num(k_total)?;
    let free_bytes = num(k_free)?.min(total_bytes);
    if total_bytes == 0 {
        return None;
    }
    Some(DiskSample {
        total_bytes,
        free_bytes,
        used_pct: (total_bytes - free_bytes) as f64 / total_bytes as f64 * 100.0,
    })
}
