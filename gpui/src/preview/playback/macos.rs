//! Keep native media on the main thread. The Rust dialog
//! owns their lifetime, including when a file is replaced using Left/Right.
use super::{Kind, Snapshot, UNPLAYABLE};
use crate::preview::macos::{frame, host};
use gpui::{Bounds, Pixels, Window};
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_av_foundation::{
    AVAssetReferenceRestrictions, AVPlayer, AVPlayerItem, AVPlayerItemStatus, AVPlayerLayer,
    AVPlayerStatus, AVPlayerTimeControlStatus, AVURLAsset, AVURLAssetReferenceRestrictionsKey,
};
use objc2_core_media::{CMTime, kCMTimeZero};
use objc2_foundation::{NSDictionary, NSNumber, NSURL};
use objc2_quartz_core::CATransaction;
use std::path::Path;

pub(super) struct Player {
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    layer: Option<Retained<AVPlayerLayer>>,
}

impl Player {
    pub fn new(path: &Path, kind: Kind, window: &Window) -> Result<Self, &'static str> {
        let mtm = MainThreadMarker::new().ok_or(UNPLAYABLE)?;
        let url = NSURL::from_file_path(path).ok_or(UNPLAYABLE)?;
        // SAFETY: use a local file URL and an NSNumber for the restrictions
        // key. A movie may only use media in the selected container.
        unsafe {
            let restriction = NSNumber::new_usize(AVAssetReferenceRestrictions::ForbidAll.0);
            let options = NSDictionary::from_slices(
                &[AVURLAssetReferenceRestrictionsKey],
                &[&*restriction as &AnyObject],
            );
            let asset = AVURLAsset::URLAssetWithURL_options(&url, Some(&options));
            let item = AVPlayerItem::playerItemWithAsset(&asset, mtm);
            let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
            // AVPlayerLayer's default video gravity is resizeAspect. Decoding,
            // rotation, letterboxing and presentation stay in AVFoundation.
            let layer = if kind == Kind::Video {
                let parent = host(window)
                    .and_then(|view| view.layer())
                    .ok_or(UNPLAYABLE)?;
                let layer = AVPlayerLayer::playerLayerWithPlayer(Some(&player));
                parent.addSublayer(&layer);
                Some(layer)
            } else {
                None
            };
            Ok(Self {
                player,
                item,
                layer,
            })
        }
    }

    pub fn place(&self, bounds: Bounds<Pixels>, _: &Window) {
        let Some(layer) = &self.layer else { return };
        let Some(parent) = layer.superlayer() else {
            return;
        };
        let rect = frame(
            bounds,
            parent.bounds().size.height,
            parent.isGeometryFlipped(),
        );
        if layer.frame() != rect {
            CATransaction::begin();
            CATransaction::setDisableActions(true);
            layer.setFrame(rect);
            CATransaction::commit();
        }
    }

    pub fn snapshot(&self) -> Result<Option<Snapshot>, &'static str> {
        // SAFETY: The player and item are retained for this entire query.
        unsafe {
            if self.item.status() == AVPlayerItemStatus::Failed
                || self.player.status() == AVPlayerStatus::Failed
            {
                return Err(UNPLAYABLE);
            }
            if self.item.status() != AVPlayerItemStatus::ReadyToPlay {
                return Ok(None);
            }
            if self.layer.is_some() && self.item.presentationSize().width <= 0. {
                return Err(UNPLAYABLE);
            }
            Ok(Some(Snapshot {
                duration: self.item.duration().seconds(),
                elapsed: self.player.currentTime().seconds(),
                playing: self.player.timeControlStatus() != AVPlayerTimeControlStatus::Paused,
                muted: self.player.isMuted(),
            }))
        }
    }

    pub fn play(&self, play: bool) {
        unsafe {
            if play {
                self.player.play()
            } else {
                self.player.pause()
            }
        }
    }

    pub fn mute(&self, mute: bool) {
        unsafe { self.player.setMuted(mute) }
    }

    pub fn seek(&self, seconds: f64) {
        // The default tolerance can snap to a keyframe several seconds away.
        unsafe {
            self.player.seekToTime_toleranceBefore_toleranceAfter(
                CMTime::with_seconds(seconds, 600),
                kCMTimeZero,
                kCMTimeZero,
            )
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            self.player.pause();
            if let Some(layer) = self.layer.take() {
                layer.removeFromSuperlayer();
                layer.setPlayer(None);
            }
            self.player.replaceCurrentItemWithPlayerItem(None);
        }
    }
}
