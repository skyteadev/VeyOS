//! Wire-level VirtIO-GPU 2D protocol helpers.
//!
//! This module has no kernel dependencies so its bounds and queue layout rules
//! can be exercised on the host as well as in the guest.

#[path = "transport.rs"]
pub mod transport;

pub const GPU_CMD_GET_DISPLAY_INFO: u32 = 0x0100;
pub const GPU_CMD_RESOURCE_CREATE_2D: u32 = 0x0101;
pub const GPU_CMD_RESOURCE_UNREF: u32 = 0x0102;
pub const GPU_CMD_SET_SCANOUT: u32 = 0x0103;
pub const GPU_CMD_RESOURCE_FLUSH: u32 = 0x0104;
pub const GPU_CMD_TRANSFER_TO_HOST_2D: u32 = 0x0105;
pub const GPU_CMD_RESOURCE_ATTACH_BACKING: u32 = 0x0106;
pub const GPU_CMD_RESOURCE_DETACH_BACKING: u32 = 0x0107;
pub const GPU_RESP_OK_NODATA: u32 = 0x1100;
pub const GPU_RESP_OK_DISPLAY_INFO: u32 = 0x1101;
pub const GPU_RESP_ERR_UNSPEC: u32 = 0x1200;
pub const GPU_RESP_ERR_OUT_OF_MEMORY: u32 = 0x1201;
pub const GPU_RESP_ERR_INVALID_SCANOUT_ID: u32 = 0x1202;
pub const GPU_RESP_ERR_INVALID_RESOURCE_ID: u32 = 0x1203;
pub const GPU_RESP_ERR_INVALID_CONTEXT_ID: u32 = 0x1204;
pub const GPU_RESP_ERR_INVALID_PARAMETER: u32 = 0x1205;

pub const GPU_FORMAT_B8G8R8X8_UNORM: u32 = 1;
pub const GPU_FORMAT_R8G8B8X8_UNORM: u32 = 2;
pub const GPU_MAX_SCANOUTS: usize = 16;
pub const GPU_RESPONSE_HEADER_LEN: usize = 24;
pub const GPU_DISPLAY_INFO_LEN: usize = GPU_RESPONSE_HEADER_LEN + GPU_MAX_SCANOUTS * 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn validate(self, surface_width: u32, surface_height: u32) -> Option<Self> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let right = self.x.checked_add(self.width)?;
        let bottom = self.y.checked_add(self.height)?;
        if right > surface_width || bottom > surface_height {
            return None;
        }
        Some(self)
    }

    /// Coalesce two clipped dirty regions. If their bounding box would resend
    /// most of the surface, promote to a full-frame update instead.
    pub fn merge_dirty(self, other: Self, width: u32, height: u32) -> Option<Self> {
        let a = self.validate(width, height)?;
        let b = other.validate(width, height)?;
        let x = a.x.min(b.x);
        let y = a.y.min(b.y);
        let right = a.x.checked_add(a.width)?.max(b.x.checked_add(b.width)?);
        let bottom = a.y.checked_add(a.height)?.max(b.y.checked_add(b.height)?);
        let merged = Self {
            x,
            y,
            width: right.checked_sub(x)?,
            height: bottom.checked_sub(y)?,
        };
        let surface_area = (width as u64).checked_mul(height as u64)?;
        let merged_area = (merged.width as u64).checked_mul(merged.height as u64)?;
        if surface_area != 0 && merged_area.saturating_mul(4) >= surface_area.saturating_mul(3) {
            Some(Self {
                x: 0,
                y: 0,
                width,
                height,
            })
        } else {
            Some(merged)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayMode {
    pub scanout_id: u32,
    pub width: u32,
    pub height: u32,
}

pub const GPU_EVENT_DISPLAY: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisplayChange {
    NoEvent,
    Unchanged,
    Reconfigure(DisplayMode),
    Disabled,
}

/// Classify a device-config display event using the reported scanout count
/// and a fully validated GET_DISPLAY_INFO response.
pub fn classify_display_change(
    events: u32,
    scanout_count: u32,
    current: DisplayMode,
    response: &[u8],
) -> DisplayChange {
    if events == 0 {
        return DisplayChange::NoEvent;
    }
    if events & GPU_EVENT_DISPLAY == 0 {
        return DisplayChange::Unchanged;
    }
    let Some(mode) = parse_display_info(response) else {
        return DisplayChange::Disabled;
    };
    if mode.scanout_id >= scanout_count || mode.scanout_id >= GPU_MAX_SCANOUTS as u32 {
        return DisplayChange::Disabled;
    }
    if mode == current {
        DisplayChange::Unchanged
    } else {
        DisplayChange::Reconfigure(mode)
    }
}

/// Parse a VirtIO-GPU display-info response after checking its response type
/// and complete fixed-size payload. The display-info wire struct has 16
/// 24-byte scanout records after the 24-byte control header.
pub fn parse_display_info(bytes: &[u8]) -> Option<DisplayMode> {
    if bytes.len() < GPU_DISPLAY_INFO_LEN || read_u32(bytes, 0)? != GPU_RESP_OK_DISPLAY_INFO {
        return None;
    }

    // Prefer the target mode, otherwise choose the largest enabled scanout.
    let mut selected: Option<DisplayMode> = None;
    for scanout_id in 0..GPU_MAX_SCANOUTS {
        let offset = GPU_RESPONSE_HEADER_LEN.checked_add(scanout_id.checked_mul(24)?)?;
        let width = read_u32(bytes, offset + 8)?;
        let height = read_u32(bytes, offset + 12)?;
        let enabled = read_u32(bytes, offset + 16)?;
        if enabled == 0 || width == 0 || height == 0 {
            continue;
        }
        if width > 16_384 || height > 16_384 || width.checked_mul(height).is_none() {
            continue;
        }
        let mode = DisplayMode {
            scanout_id: scanout_id as u32,
            width,
            height,
        };
        if width == 1280 && height == 720 {
            return Some(mode);
        }
        if selected.is_none_or(|old| {
            (width as u64) * (height as u64) > (old.width as u64) * (old.height as u64)
        }) {
            selected = Some(mode);
        }
    }
    selected
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SplitQueueLayout {
    pub queue_size: u16,
    pub avail_offset: usize,
    pub used_offset: usize,
    pub total_size: usize,
}

impl SplitQueueLayout {
    /// VirtIO split-ring layout with the used ring aligned to 4096 bytes as
    /// required by modern VirtIO PCI queue alignment.
    pub fn new(queue_size: u16) -> Option<Self> {
        if queue_size < 2 || !queue_size.is_power_of_two() {
            return None;
        }
        let desc_bytes = (queue_size as usize).checked_mul(16)?;
        let avail_offset = desc_bytes;
        let avail_bytes = 6usize.checked_add((queue_size as usize).checked_mul(2)?)?;
        let used_unaligned = avail_offset.checked_add(avail_bytes)?;
        let used_offset = used_unaligned.checked_add(4095)? & !4095;
        let used_bytes = 6usize.checked_add((queue_size as usize).checked_mul(8)?)?;
        let total_size = used_offset.checked_add(used_bytes)?;
        Some(Self {
            queue_size,
            avail_offset,
            used_offset,
            total_size,
        })
    }
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let value = bytes.get(offset..end)?;
    Some(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u32(out: &mut [u8], offset: usize, value: u32) {
        out[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn dirty_regions_merge_and_promote_when_bounding_box_is_large() {
        let a = Rect {
            x: 10,
            y: 10,
            width: 20,
            height: 20,
        };
        let b = Rect {
            x: 25,
            y: 15,
            width: 20,
            height: 20,
        };
        assert_eq!(
            a.merge_dirty(b, 100, 100),
            Some(Rect {
                x: 10,
                y: 10,
                width: 35,
                height: 25
            })
        );
        let c = Rect {
            x: 70,
            y: 70,
            width: 30,
            height: 30,
        };
        assert_eq!(
            a.merge_dirty(c, 100, 100),
            Some(Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100
            })
        );
        assert_eq!(
            a.merge_dirty(
                Rect {
                    x: 100,
                    y: 1,
                    width: 1,
                    height: 1
                },
                100,
                100
            ),
            None
        );
    }

    #[test]
    fn display_change_classification_handles_events_modes_and_disable() {
        let current = DisplayMode {
            scanout_id: 0,
            width: 800,
            height: 600,
        };
        assert_eq!(
            classify_display_change(0, 1, current, &[]),
            DisplayChange::NoEvent
        );
        assert_eq!(
            classify_display_change(2, 1, current, &[]),
            DisplayChange::Unchanged
        );
        let mut response = [0u8; GPU_DISPLAY_INFO_LEN];
        put_u32(&mut response, 0, GPU_RESP_OK_DISPLAY_INFO);
        put_u32(&mut response, 32, 1024);
        put_u32(&mut response, 36, 768);
        put_u32(&mut response, 40, 1);
        assert_eq!(
            classify_display_change(GPU_EVENT_DISPLAY, 1, current, &response),
            DisplayChange::Reconfigure(DisplayMode {
                scanout_id: 0,
                width: 1024,
                height: 768
            })
        );
        assert_eq!(
            classify_display_change(GPU_EVENT_DISPLAY, 0, current, &response),
            DisplayChange::Disabled
        );
        assert_eq!(
            classify_display_change(GPU_EVENT_DISPLAY, 1, current, &[]),
            DisplayChange::Disabled
        );
    }

    #[test]
    fn display_info_selects_preferred_enabled_mode() {
        let mut bytes = [0u8; GPU_DISPLAY_INFO_LEN];
        put_u32(&mut bytes, 0, GPU_RESP_OK_DISPLAY_INFO);
        put_u32(&mut bytes, 32, 1024);
        put_u32(&mut bytes, 36, 768);
        put_u32(&mut bytes, 40, 1);
        put_u32(&mut bytes, 56, 1280);
        put_u32(&mut bytes, 60, 720);
        put_u32(&mut bytes, 64, 1);
        assert_eq!(
            parse_display_info(&bytes),
            Some(DisplayMode {
                scanout_id: 1,
                width: 1280,
                height: 720
            })
        );
    }

    #[test]
    fn display_info_rejects_short_bad_or_disabled_responses() {
        let mut bytes = [0u8; GPU_DISPLAY_INFO_LEN];
        assert_eq!(parse_display_info(&bytes), None);
        put_u32(&mut bytes, 0, GPU_RESP_OK_DISPLAY_INFO);
        assert_eq!(parse_display_info(&bytes[..GPU_DISPLAY_INFO_LEN - 1]), None);
        put_u32(&mut bytes, 32, 640);
        put_u32(&mut bytes, 36, 480);
        assert_eq!(parse_display_info(&bytes), None);
    }

    #[test]
    fn rectangle_validation_catches_bounds_and_overflow() {
        assert!(Rect {
            x: 3,
            y: 4,
            width: 2,
            height: 2
        }
        .validate(5, 6)
        .is_some());
        assert!(Rect {
            x: 4,
            y: 4,
            width: 2,
            height: 2
        }
        .validate(5, 6)
        .is_none());
        assert!(Rect {
            x: u32::MAX,
            y: 0,
            width: 2,
            height: 1
        }
        .validate(u32::MAX, 1)
        .is_none());
        assert!(Rect {
            x: 0,
            y: 0,
            width: 0,
            height: 1
        }
        .validate(1, 1)
        .is_none());
    }

    #[test]
    fn queue_layout_is_aligned_and_rejects_invalid_sizes() {
        assert!(SplitQueueLayout::new(1).is_none());
        assert!(SplitQueueLayout::new(3).is_none());
        let layout = SplitQueueLayout::new(8).unwrap();
        assert_eq!(layout.avail_offset, 8 * 16);
        assert_eq!(layout.used_offset % 4096, 0);
        assert!(layout.total_size > layout.used_offset);
    }
}
