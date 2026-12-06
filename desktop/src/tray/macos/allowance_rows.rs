use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2::{rc::Retained, runtime::NSObjectProtocol};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSColor, NSFont, NSFontAttributeName,
    NSForegroundColorAttributeName, NSMenu, NSMenuItem, NSTextField, NSView,
};
use objc2_foundation::{NSMutableAttributedString, NSPoint, NSRange, NSRect, NSSize, NSString};

struct Label {
    provider: String,
    subtitle: Retained<NSString>,
    text: Retained<NSTextField>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Label]
    struct AllowanceView;

    unsafe impl NSObjectProtocol for AllowanceView {}

    impl AllowanceView {
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> Option<Retained<NSView>> {
            None
        }
    }
);

pub(crate) fn strip_action(item: &NSMenuItem) {
    // The row is already disabled. Also remove the native target/action so it
    // cannot dispatch a menu command even if invoked directly.
    unsafe {
        item.setAction(None);
        item.setTarget(None);
    }
}

pub(crate) fn install(item: &NSMenuItem, provider: &str, name: &str) {
    let mtm = MainThreadMarker::from(item);
    let subtitle = NSString::from_str(name);
    let value = two_line_title(&item.title(), &subtitle, true);
    let text = NSTextField::labelWithAttributedString(&value, mtm);
    text.setMaximumNumberOfLines(2);
    text.sizeToFit();
    let inset = NSPoint::new(12.0, 2.0);
    let fitted = text.frame().size;
    let size = NSSize::new(fitted.width + 2.0 * inset.x, fitted.height + 2.0 * inset.y);
    let frame = NSRect::new(NSPoint::ZERO, size);
    let view: Retained<AllowanceView> = unsafe {
        msg_send![
            super(AllowanceView::alloc(mtm).set_ivars(Label {
                provider: provider.to_owned(),
                subtitle,
                text,
            })),
            initWithFrame: frame
        ]
    };
    let text = &view.ivars().text;
    text.setFrameOrigin(inset);
    text.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    view.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);
    view.addSubview(text);
    item.setView(Some(&view));
}

pub(crate) fn update_visible(menu: &NSMenu, title: impl Fn(&str) -> Option<String>) {
    for item in menu.itemArray().iter() {
        let Some(view) = item
            .view()
            .and_then(|view| view.downcast::<AllowanceView>().ok())
        else {
            continue;
        };
        let label = view.ivars();
        if let Some(title) = title(&label.provider) {
            let value = two_line_title(&NSString::from_str(&title), &label.subtitle, true);
            // Keep the item's view, frame and activation state stable during tracking.
            label.text.setAttributedStringValue(&value);
        }
    }
}

pub(super) fn two_line_title(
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
