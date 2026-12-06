#[cfg(target_os = "macos")]
#[path = "../src/tray/macos/allowance_rows.rs"]
mod allowance_rows;

#[cfg(target_os = "macos")]
fn main() {
    use objc2::{MainThreadMarker, MainThreadOnly, sel};
    use objc2_app_kit::{
        NSApplication, NSMenu, NSMenuDidRemoveItemNotification, NSMenuItem, NSTextField,
    };
    use objc2_foundation::{NSNotificationCenter, NSPoint, NSString};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    let mtm = MainThreadMarker::new().expect("AppKit tests run on the process main thread");
    let _application = NSApplication::sharedApplication(mtm);
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    let action = |title| unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(sel!(performClose:)),
            &NSString::from_str(""),
        )
    };
    let quota = action("75%");
    quota.setEnabled(false);
    menu.addItem(&quota);
    allowance_rows::strip_action(&quota);
    allowance_rows::install(&quota, "configured-provider", "Provider");
    let settings = action("Settings");
    menu.addItem(&settings);
    let original_view = quota.view().unwrap();
    let original_frame = original_view.frame();
    let label = original_view
        .subviews()
        .objectAtIndex(0)
        .downcast::<NSTextField>()
        .unwrap();
    let original_label_frame = label.frame();
    let removed = Arc::new(AtomicBool::new(false));
    let notified = removed.clone();
    let callback = block2::RcBlock::new(move |_| notified.store(true, Ordering::Relaxed));
    let center = NSNotificationCenter::defaultCenter();
    let observer = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(NSMenuDidRemoveItemNotification),
            Some(&menu),
            None,
            &callback,
        )
    };

    for title in ["100%", "3% · 4 h", "—"] {
        allowance_rows::update_visible(&menu, |provider| match provider {
            "configured-provider" => Some(title.to_owned()),
            "new-provider" => Some("50%".to_owned()),
            _ => None,
        });
        let current = quota.view().unwrap();
        assert!(std::ptr::eq(&*current, &*original_view));
        assert_eq!(current.frame(), original_frame);
        assert_eq!(label.frame(), original_label_frame);
        assert_eq!(
            label.stringValue().to_string(),
            format!("{title}\nProvider")
        );
        assert!(current.hitTest(NSPoint::new(15.0, 4.0)).is_none());
        assert!(!quota.isEnabled());
        assert!(quota.action().is_none() && quota.target().is_none());
        assert_eq!(menu.numberOfItems(), 2);
        assert!(std::ptr::eq(&*menu.itemAtIndex(1).unwrap(), &*settings));
        assert!(settings.isEnabled() && settings.action().is_some());
    }
    assert!(!removed.load(Ordering::Relaxed));
    menu.removeItemAtIndex(0);
    assert!(removed.load(Ordering::Relaxed));
    unsafe { center.removeObserver((*observer).as_ref()) };
}

#[cfg(not(target_os = "macos"))]
fn main() {}
