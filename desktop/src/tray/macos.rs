//! Native subtitle presentation, retaining the menu item's action and keyboard behavior.
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{NSObject, NSObjectProtocol, ProtocolObject},
    sel,
};
use objc2_app_kit::{NSEventTrackingRunLoopMode, NSMenu, NSMenuDelegate};
use objc2_foundation::{NSArray, NSRunLoop, NSRunLoopCommonModes, NSString};
use std::{
    cell::{Cell, RefCell},
    sync::Mutex,
};
use tauri::{Manager, menu::Menu};

#[path = "macos/allowance_rows.rs"]
pub(super) mod allowance_rows;

pub(super) fn native(menu: &impl tauri::menu::ContextMenu) -> &NSMenu {
    // Tauri owns the native pointer for the lifetime of its menu handle.
    unsafe { &*menu.inner_context().ns_menu().cast::<NSMenu>() }
}

struct AllowanceMenu {
    app: tauri::AppHandle,
    tracking: Cell<bool>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = AllowanceMenu]
    struct AllowanceMenuDelegate;

    unsafe impl NSObjectProtocol for AllowanceMenuDelegate {}

    #[allow(non_snake_case)]
    unsafe impl NSMenuDelegate for AllowanceMenuDelegate {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menuNeedsUpdate(&self, menu: &NSMenu) {
            if !self.ivars().tracking.get() {
                super::allowance::prepare(&self.ivars().app, menu);
            }
        }

        #[unsafe(method(menuWillOpen:))]
        fn menuWillOpen(&self, _menu: &NSMenu) {
            self.ivars().tracking.set(true);
            if let Some(recheck) = self.ivars().app.try_state::<crate::host_menu::Recheck>() {
                recheck.opened();
            }
            super::allowance::refresh(&self.ivars().app);
        }

        #[unsafe(method(menuDidClose:))]
        fn menuDidClose(&self, _menu: &NSMenu) {
            self.ivars().tracking.set(false);
            if let Some(recheck) = self.ivars().app.try_state::<crate::host_menu::Recheck>() {
                recheck.closed();
            }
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
                super(AllowanceMenuDelegate::alloc(mtm).set_ivars(AllowanceMenu {
                    app: app.clone(),
                    tracking: Cell::new(false),
                })),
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
    // Only the text of existing allowance views can change in this mode.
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
) -> tauri::Result<()> {
    let menu = menu.clone();
    app.run_on_main_thread(move || {
        let native = native(&menu);
        for (index, subtitle) in subtitles.iter().enumerate() {
            let Some(item) = native.itemAtIndex((index + first_item) as isize) else {
                continue;
            };
            let subtitle = NSString::from_str(subtitle);
            if item.respondsToSelector(sel!(setSubtitle:)) {
                item.setSubtitle(Some(&subtitle));
            } else {
                let value = allowance_rows::two_line_title(&item.title(), &subtitle, false);
                item.setAttributedTitle(Some(&value));
            }
        }
    })
}
