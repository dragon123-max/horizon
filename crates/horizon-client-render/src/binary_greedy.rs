//! 16 x 16 binary greedy meshing helpers.
//!
//! Each face plane is represented by one `u64`; set bits are occupied cells.
//! Rectangles are extracted with shifts and masks rather than a pairwise quad scan.

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread;

use crate::gl_backend::BakedVertexLight;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

pub fn greedy_rectangles(mask: u64) -> Vec<Rect> {
    let mut remaining = mask;
    let mut result = Vec::new();
    while remaining != 0 {
        let bit = remaining.trailing_zeros();
        let x = bit % 16;
        let y = bit / 16;

        let mut width = 1u32;
        while x + width < 16 && (remaining & (1u64 << (y * 16 + x + width))) != 0 {
            width += 1;
        }

        let mut height = 1u32;
        'height: while y + height < 16 {
            for dx in 0..width {
                if remaining & (1u64 << ((y + height) * 16 + x + dx)) == 0 {
                    break 'height;
                }
            }
            height += 1;
        }

        for dy in 0..height {
            for dx in 0..width {
                remaining &= !(1u64 << ((y + dy) * 16 + x + dx));
            }
        }
        result.push(Rect {
            x,
            y,
            width,
            height,
        });
    }
    result
}

pub fn baked_rectangle_light(
    side1_opaque: bool,
    side2_opaque: bool,
    corner_opaque: bool,
    sky: u32,
    torch: u32,
) -> BakedVertexLight {
    let occluded = u32::from(side1_opaque) + u32::from(side2_opaque);
    let ao = if occluded == 2 {
        0
    } else if occluded == 1 || corner_opaque {
        1
    } else {
        3
    };
    BakedVertexLight::new(sky, torch, ao)
}

struct Job {
    mask: u64,
    reply: SyncSender<Vec<Rect>>,
}

/// One dedicated, low-priority background meshing worker.
pub struct BinaryGreedyWorker {
    jobs: SyncSender<Job>,
}

impl BinaryGreedyWorker {
    pub fn spawn() -> std::io::Result<Self> {
        let (jobs, inbox) = sync_channel::<Job>(1);
        thread::Builder::new()
            .name("binary-greedy-meshing".into())
            .spawn(move || {
                let _ = horizon_threads::behind_server();
                while let Ok(job) = inbox.recv() {
                    let _ = job.reply.send(greedy_rectangles(job.mask));
                }
            })?;
        Ok(Self { jobs })
    }

    pub fn submit(
        &self,
        mask: u64,
    ) -> Result<Receiver<Vec<Rect>>, std::sync::mpsc::SendError<Job>> {
        let (reply_tx, reply_rx) = sync_channel(1);
        self.jobs.send(Job {
            mask,
            reply: reply_tx,
        })?;
        Ok(reply_rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_a_full_row() {
        let mask = (1u64 << 16) - 1;
        assert_eq!(
            greedy_rectangles(mask),
            vec![Rect {
                x: 0,
                y: 0,
                width: 16,
                height: 1,
            }]
        );
    }

    #[test]
    fn merges_a_square() {
        let mut mask = 0;
        for y in 0..2 {
            for x in 0..2 {
                mask |= 1u64 << (y * 16 + x);
            }
        }
        assert_eq!(
            greedy_rectangles(mask),
            vec![Rect {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            }]
        );
    }

    #[test]
    fn bakes_corner_ao_without_overlighting() {
        let enclosed = baked_rectangle_light(true, true, true, 15, 15);
        assert_eq!(enclosed.ao, 0);

        let open = baked_rectangle_light(false, false, false, 15, 15);
        assert_eq!(open.ao, 3);
    }
}
