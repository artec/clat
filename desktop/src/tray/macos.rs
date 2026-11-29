//! Native subtitle presentation, retaining the menu item's action and keyboard behavior.
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_app_kit::{
    NSColor, NSEventTrackingRunLoopMode, NSFont, NSFontAttributeName,
    NSForegroundColorAttributeName, NSMenu, NSMenuDelegate, NSTextField, NSView,
};
use objc2_foundation::{
    NSArray, NSMutableAttributedString, NSPoint, NSRange, NSRect, NSRunLoop, NSRunLoopCommonModes,
    NSSize, NSString,
};
use std::{cell::RefCell, sync::Mutex};
use tauri::menu::Menu;

fn native(menu: &impl tauri::menu::ContextMenu) -> &NSMenu {
    // Tauri owns the native pointer for the lifetime of its menu handle.
    unsafe { &*menu.inner_context().ns_menu().cast::<NSMenu>() }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = tauri::AppHandle]
    struct AllowanceMenuDelegate;

    unsafe impl NSObjectProtocol for AllowanceMenuDelegate {}

    #[allow(non_snake_case)]
    unsafe impl NSMenuDelegate for AllowanceMenuDelegate {
        #[unsafe(method(menuWillOpen:))]
        fn menuWillOpen(&self, _menu: &NSMenu) {
            super::allowance::refresh(self.ivars());
        }
    }
);

thread_local! {
    static ALLOWANCE_DELEGATE: RefCell<Option<Retained<AllowanceMenuDelegate>>> = const { RefCell::new(None) };
}

pub(super) fn watch_allowances(app: &tauri::AppHandle, menu: Option<&Menu<tauri::Wry>>) {
    let mtm = MainThreadMarker::new().expect("native tray menu on main thread");
    let delegate = menu.map(|menu| {
        let delegate: Retained<AllowanceMenuDelegate> = unsafe {
            msg_send![
                super(AllowanceMenuDelegate::alloc(mtm).set_ivars(app.clone())),
                init
            ]
        };
        native(menu).setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        delegate
    });
    ALLOWANCE_DELEGATE.replace(delegate);
}

pub(super) fn during_tracking(work: impl FnOnce() + Send + 'static) {
    let work = Mutex::new(Some(work));
    let block = block2::RcBlock::new(move || {
        if let Some(work) = work.lock().expect("menu update").take() {
            work();
        }
    });
    let run_loop = NSRunLoop::mainRunLoop();
    // Native popup tracking uses a nested run loop. Deliver the same update
    // whether the user has kept the menu open or already dismissed it.
    unsafe {
        let modes = NSArray::from_slice(&[NSRunLoopCommonModes, NSEventTrackingRunLoopMode]);
        run_loop.performInModes_block(&modes, &block);
    }
    run_loop.getCFRunLoop().wake_up();
}

pub(crate) fn style(
    app: &tauri::AppHandle,
    menu: &Menu<tauri::Wry>,
    subtitles: Vec<String>,
    first_item: usize,
    live: bool,
) -> tauri::Result<()> {
    let menu = menu.clone();
    app.run_on_main_thread(move || {
        let native = native(&menu);
        for (index, subtitle) in subtitles.iter().enumerate() {
            let Some(item) = native.itemAtIndex((index + first_item) as isize) else {
                continue;
            };
            let subtitle = NSString::from_str(subtitle);
            if !live && item.respondsToSelector(sel!(setSubtitle:)) {
                item.setSubtitle(Some(&subtitle));
            } else {
                let value = two_line_title(&item.title(), &subtitle, live);
                if live {
                    // Read-only native rows are otherwise dimmed as a whole. Updating
                    // an open row via setSubtitle: can also abort on macOS 15.
                    item.setView(Some(&allowance_label(&value)));
                } else {
                    item.setAttributedTitle(Some(&value));
                }
            }
        }
    })
}

fn two_line_title(
    title: &NSString,
    subtitle: &NSString,
    live: bool,
) -> Retained<NSMutableAttributedString> {
    let value = NSMutableAttributedString::initWithString(
        NSMutableAttributedString::alloc(),
        &NSString::from_str(&format!("{title}\n{subtitle}")),
    );
    let secondary = NSRange::new(title.length() + 1, subtitle.length());
    unsafe {
        if live {
            let primary = NSRange::new(0, title.length());
            value.addAttribute_value_range(
                NSFontAttributeName,
                &NSFont::menuFontOfSize(0.0),
                primary,
            );
            value.addAttribute_value_range(
                NSForegroundColorAttributeName,
                &NSColor::labelColor(),
                primary,
            );
        }
        value.addAttribute_value_range(
            NSFontAttributeName,
            &NSFont::systemFontOfSize(11.0),
            secondary,
        );
        value.addAttribute_value_range(
            NSForegroundColorAttributeName,
            &NSColor::secondaryLabelColor(),
            secondary,
        );
    }
    value
}

fn allowance_label(value: &NSMutableAttributedString) -> Retained<NSView> {
    let mtm = MainThreadMarker::new().expect("native tray row on main thread");
    let label = NSTextField::labelWithAttributedString(value, mtm);
    label.setMaximumNumberOfLines(2);
    label.sizeToFit();
    let inset = NSPoint::new(12.0, 2.0);
    let fitted = label.frame().size;
    let size = NSSize::new(fitted.width + 2.0 * inset.x, fitted.height + 2.0 * inset.y);
    let frame = NSRect::new(NSPoint::ZERO, size);
    let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
    label.setFrameOrigin(inset);
    view.addSubview(&label);
    view
}
