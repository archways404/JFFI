use super::{Content, ImageId, Page, RenderImage, decode};
use image::{Frame, RgbaImage};

fn raster(page: usize, width: u32) -> Content {
    raster_size(page, width, width * 2)
}

fn raster_size(page: usize, width: u32, height: u32) -> Content {
    let image = RenderImage::new([Frame::new(RgbaImage::new(width, height))]);
    Content::Pdf {
        data: vec![page as u8].into(),
        page,
        total: 10,
        ratio: 0.5,
        image: image.into(),
    }
}

fn image_id(content: &Content) -> ImageId {
    let Content::Pdf { image, .. } = content else {
        panic!()
    };
    image.id
}

#[test]
fn only_the_latest_settled_zoom_can_start_or_finish() {
    let mut page = Page::default();
    let mut content = raster(2, 100);
    let initial = image_id(&content);
    assert_eq!(page.measure(&content, None, 300., false), None);
    let first = page.measure(&content, Some(2.), 200., false).unwrap();
    // Paint and pan at the same size leave the debounce timer alone.
    assert_eq!(page.measure(&content, Some(2.), 200., false), None);
    let latest = page.measure(&content, Some(3.), 300., false).unwrap();
    assert!(!page.current(first, &content, Some(2.)));
    assert!(page.current(latest, &content, Some(3.)));
    assert!(!page.current(latest, &content, None));
    assert!(!page.current(latest, &content, Some(4.)));

    // Resizing mid-render invalidates the running result. There is no
    // queued job until its slot is returned and we measure the page again.
    assert_eq!(page.measure(&content, Some(3.), 320., true), None);
    assert_eq!(page.measure(&content, Some(3.), 340., true), None);
    assert!(
        page.install(latest, &mut content, Some(3.), Ok(raster(2, 300)))
            .is_none()
    );
    assert_eq!(image_id(&content), initial);
    assert_eq!(
        page.measure(&content, Some(3.), 340., false).unwrap().width,
        340
    );
    assert_eq!(page.measure(&content, None, 100., false), None);
    assert!(page.detail.target.is_none());
}

#[test]
fn rapid_page_changes_and_reopening_the_same_page_discard_old_renders() {
    let mut page = Page::default();
    let mut content = raster(2, 100);
    let request = page.measure(&content, Some(2.), 200., false).unwrap();
    for next in [3, 4, 5, 3, 2] {
        page.begin(next);
        assert_eq!(page.measure(&content, Some(2.), 200., false), None);
    }
    assert!(
        page.install(request, &mut content, Some(2.), Ok(raster(2, 200)))
            .is_none()
    );
    assert_eq!(page.pending, Some(2));
    content = page.finish(Ok(raster(2, 100))).unwrap().unwrap();
    let next = page.measure(&content, Some(2.), 200., false).unwrap();
    assert_ne!(request.original, next.original);
    assert!(
        page.install(request, &mut content, Some(2.), Ok(raster(2, 200)))
            .is_none()
    );
    assert_eq!(image_id(&content), next.original);
    let reopened = raster(2, 100);
    assert!(!page.current(next, &reopened, Some(2.)));
    assert!(!page.current(next, &raster(3, 100), Some(2.)));
}

#[test]
fn failed_or_inferior_detail_keeps_the_readable_page_and_does_not_retry_on_paint() {
    let mut page = Page::default();
    let mut content = raster(3, 100);
    let initial = image_id(&content);
    let stale = page.measure(&content, Some(2.), 200., false).unwrap();
    page.begin(4);
    assert!(page.finish(Err("Damaged page".into())).is_none());
    // A failed page turn leaves the exact same image visible. It still
    // invalidated the earlier render and must keep the navigation error.
    assert_eq!(page.measure(&content, Some(2.), 200., true), None);
    assert!(
        page.install(stale, &mut content, Some(2.), Ok(raster(3, 200)))
            .is_none()
    );
    let request = page.measure(&content, Some(2.), 200., false).unwrap();
    for result in [
        Err("Detail failed".into()),
        decode(|| panic!("decoder failed")),
        Ok(raster(3, 90)),
        Ok(raster(3, 100)),
        Ok(raster_size(3, 200, 190)),
        Ok(raster(4, 200)),
    ] {
        assert!(
            page.install(request, &mut content, Some(2.), result)
                .is_none()
        );
        assert_eq!(image_id(&content), initial);
        assert_eq!(page.error.as_deref(), Some("Damaged page"));
        assert_eq!(page.measure(&content, Some(2.), 200., false), None);
    }
    assert!(page.measure(&content, Some(3.), 300., false).is_some());
}

#[test]
fn a_better_raster_replaces_only_the_image_and_releases_the_old_one() {
    let mut page = Page::default();
    let mut content = raster(3, 100);
    let request = page.measure(&content, Some(2.), 200., false).unwrap();
    let mut replacement = raster(3, 200);
    let next = image_id(&replacement);
    if let Content::Pdf {
        data, total, ratio, ..
    } = &mut replacement
    {
        *data = vec![42].into();
        *total = 1;
        *ratio = 0.501;
    }
    let old = page
        .install(request, &mut content, Some(2.), Ok(replacement))
        .unwrap();
    assert_eq!(old.id, request.original);
    assert_eq!(image_id(&content), next);
    assert!(matches!(&content, Content::Pdf {
        page: 3, total: 10, ratio: 0.5, data, ..
    } if data.as_ref() == [3]));
    assert_eq!(page.measure(&content, Some(2.), 200., false), None);
    assert_eq!(page.measure(&content, Some(1.5), 150., false), None);
}
