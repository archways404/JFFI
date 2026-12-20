use std::path::Path;

#[cfg(target_os = "macos")]
pub fn generate(path: &Path) -> Option<Vec<u8>> {
    use block2::RcBlock;
    use objc2::{AnyThread, rc::autoreleasepool};
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_foundation::{NSDictionary, NSError, NSSize, NSURL};
    use objc2_quick_look_thumbnailing::{
        QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes as Types,
        QLThumbnailGenerator, QLThumbnailRepresentation,
    };
    use std::{sync::mpsc::sync_channel, time::Duration};

    autoreleasepool(|_| unsafe {
        let url = NSURL::from_file_path(path)?;
        let generator = QLThumbnailGenerator::sharedGenerator();
        let request =
            QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
                QLThumbnailGenerationRequest::alloc(),
                &url,
                NSSize::new(72.0, 54.0),
                1.0,
                Types::Thumbnail | Types::LowQualityThumbnail,
            );
        let (send, receive) = sync_channel(1);
        let complete = RcBlock::new(
            move |thumbnail: *mut QLThumbnailRepresentation, _: *mut NSError| {
                let bytes = autoreleasepool(|_| {
                    let image = thumbnail.as_ref()?.CGImage();
                    let bitmap =
                        NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
                    bitmap
                        .representationUsingType_properties(
                            NSBitmapImageFileType::PNG,
                            &NSDictionary::new(),
                        )
                        .map(|data| data.to_vec())
                });
                let _ = send.try_send(bytes);
            },
        );
        generator.generateBestRepresentationForRequest_completionHandler(&request, &complete);
        match receive.recv_timeout(Duration::from_secs(8)) {
            Ok(bytes) => bytes,
            Err(_) => {
                generator.cancelRequest(&request);
                None
            }
        }
    })
}

#[cfg(windows)]
pub fn generate(path: &Path) -> Option<Vec<u8>> {
    windows_thumbnail(path, 72, 54)
}

#[cfg(windows)]
pub(super) fn large(path: &Path) -> Option<Vec<u8>> {
    windows_thumbnail(path, 240, 180)
}

#[cfg(windows)]
fn windows_thumbnail(path: &Path, cx: i32, cy: i32) -> Option<Vec<u8>> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            Foundation::SIZE,
            Graphics::Gdi::DeleteObject,
            System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, IBindCtx},
            UI::Shell::{
                IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_THUMBNAILONLY,
            },
        },
        core::PCWSTR,
    };

    let path: Vec<u16> = dunce::simplified(path)
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let result = (|| {
            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None::<&IBindCtx>).ok()?;
            let bitmap = factory
                .GetImage(SIZE { cx, cy }, SIIGBF_THUMBNAILONLY)
                .ok()?;
            let result = bitmap_bytes(bitmap);
            let _ = DeleteObject(bitmap.into());
            result
        })();
        CoUninitialize();
        result
    }
}

#[cfg(target_os = "windows")]
fn bitmap_bytes(bitmap: windows::Win32::Graphics::Gdi::HBITMAP) -> Option<Vec<u8>> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, GetDC, GetDIBits, GetObjectW,
        ReleaseDC,
    };

    const HEADER_BYTES: usize = 54;
    unsafe {
        let mut info = BITMAP::default();
        if GetObjectW(
            bitmap.into(),
            size_of::<BITMAP>() as i32,
            Some((&mut info as *mut BITMAP).cast()),
        ) == 0
        {
            return None;
        }
        let (width, height) = (info.bmWidth, info.bmHeight);
        if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
            return None;
        }
        let bytes = (width * height * 4) as u32;
        let mut dib = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: bytes,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut out = vec![0; HEADER_BYTES + bytes as usize];
        let dc = GetDC(None);
        if dc.is_invalid() {
            return None;
        }
        let read = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(out[HEADER_BYTES..].as_mut_ptr().cast()),
            &mut dib,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        if read != height {
            return None;
        }
        // A BMP file header followed by the 40-byte DIB header and BGRA rows.
        out[0..2].copy_from_slice(b"BM");
        out[2..6].copy_from_slice(&(HEADER_BYTES as u32 + bytes).to_le_bytes());
        out[10..14].copy_from_slice(&(HEADER_BYTES as u32).to_le_bytes());
        out[14..18].copy_from_slice(&40u32.to_le_bytes());
        out[18..22].copy_from_slice(&width.to_le_bytes());
        out[22..26].copy_from_slice(&height.to_le_bytes());
        out[26..28].copy_from_slice(&1u16.to_le_bytes());
        out[28..30].copy_from_slice(&32u16.to_le_bytes());
        out[34..38].copy_from_slice(&bytes.to_le_bytes());
        Some(out)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn generate(_: &Path) -> Option<Vec<u8>> {
    None
}
