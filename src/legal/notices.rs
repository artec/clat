//! Open-source notices embedded in every shipped CLAT binary.
//!
//! The bytes are the compliance copy. Frontends only present them.

const PRODUCT: &[u8] = include_bytes!("../../licenses/THIRD-PARTY-NOTICES.txt");
const EDITOR: &[u8] = include_bytes!("../../web/vendor/THIRD-PARTY-NOTICES.txt");

pub fn product_text() -> &'static str {
    utf8(PRODUCT)
}

pub fn editor_text() -> &'static str {
    utf8(EDITOR)
}

const EDITOR_HEADING: &str = "Editor and terminal components";

/// Program notices followed by the editor and terminal component notices.
/// The notice text stays English; interface labels are translated separately.
pub fn text() -> String {
    let mut combined =
        String::with_capacity(PRODUCT.len() + EDITOR.len() + EDITOR_HEADING.len() + 80);
    combined.push_str(product_text());
    combined
        .push_str("\n========================================================================\n");
    combined.push_str(EDITOR_HEADING);
    combined.push_str("\n\n");
    combined.push_str(editor_text());
    combined
}

pub fn served(path: &str) -> Option<&'static [u8]> {
    match path {
        "/third-party-notices.txt" => Some(PRODUCT),
        "/development-licenses.txt" => Some(EDITOR),
        _ => None,
    }
}

fn utf8(bytes: &'static [u8]) -> &'static str {
    std::str::from_utf8(bytes).expect("open-source notices are utf-8")
}
