//! The icon rules (CONTRACT.md §8, §17). The UI draws an icon as a CSS mask
//! in the accent colour, so the file only describes a shape: a square SVG in
//! `currentColor` that runs, fetches and declares nothing. Build's icon
//! field applies these rules with the same messages. An `aomi:package` 1.1
//! release's icons are static shapes only: the elements and attributes
//! below, nothing that animates or filters.

/// The icon cap.
const ICON_CAP: usize = 32 * 1024;

/// A token icon's cap: drawn at 12 to 16 pixels.
const TOKEN_CAP: usize = 8 * 1024;

/// What an icon is for, which sets its rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Icon {
    /// The package icon of a release a 1.0 host could run: the Library
    /// rule as 1.0 had it.
    Library,
    /// Any other icon of a 1.1 release (package, contract, tool): static
    /// shapes, 32 KB.
    Mark,
    /// A token's: static shapes, 8 KB.
    Token,
}

/// The elements a 1.1 icon may have.
const ELEMENTS: [&str; 19] = [
    "svg",
    "g",
    "defs",
    "symbol",
    "use",
    "path",
    "rect",
    "circle",
    "ellipse",
    "line",
    "polyline",
    "polygon",
    "clipPath",
    "mask",
    "linearGradient",
    "radialGradient",
    "stop",
    "title",
    "desc",
];

/// The attributes (and `style` properties) a 1.1 icon may have.
const ATTRIBUTES: [&str; 54] = [
    "id",
    "class",
    "version",
    "viewBox",
    "preserveAspectRatio",
    "width",
    "height",
    "x",
    "y",
    "x1",
    "y1",
    "x2",
    "y2",
    "cx",
    "cy",
    "r",
    "rx",
    "ry",
    "fx",
    "fy",
    "d",
    "points",
    "transform",
    "href",
    "space",
    "style",
    "fill",
    "fill-rule",
    "fill-opacity",
    "stroke",
    "stroke-width",
    "stroke-linecap",
    "stroke-linejoin",
    "stroke-miterlimit",
    "stroke-dasharray",
    "stroke-dashoffset",
    "stroke-opacity",
    "opacity",
    "color",
    "clip-path",
    "clip-rule",
    "clipPathUnits",
    "mask",
    "maskUnits",
    "maskContentUnits",
    "offset",
    "stop-color",
    "stop-opacity",
    "gradientUnits",
    "gradientTransform",
    "spreadMethod",
    "vector-effect",
    "aria-hidden",
    "role",
];

/// The properties that carry a colour; each is `currentColor` or `none`.
const COLOURS: [&str; 6] = [
    "fill",
    "stroke",
    "color",
    "stop-color",
    "flood-color",
    "lighting-color",
];

/// Checks the icon file `name` with contents `svg` as `role` has it. The
/// error names the rule.
pub(crate) fn check_icon(name: &str, svg: &[u8], role: Icon) -> Result<(), String> {
    if !name.to_ascii_lowercase().ends_with(".svg") {
        return Err("the icon must be an .svg file".into());
    }
    let (cap, limit) = match role {
        Icon::Token => (TOKEN_CAP, "8 KB for a token icon"),
        Icon::Library | Icon::Mark => (ICON_CAP, "32 KB"),
    };
    if svg.len() > cap {
        return Err(format!(
            "the icon is {} bytes; the limit is {limit}",
            svg.len()
        ));
    }
    let text = std::str::from_utf8(svg).map_err(|_| "the icon is not UTF-8 text".to_string())?;
    let lower = text.to_ascii_lowercase();
    if lower.contains("<!doctype") || lower.contains("<!entity") {
        return Err("DOCTYPE and ENTITY declarations are not allowed".into());
    }
    let doc = roxmltree::Document::parse(text)
        .map_err(|_| "the icon is not well-formed XML".to_string())?;
    let root = doc.root_element();
    if root.tag_name().name() != "svg" {
        return Err("the root element must be <svg>".into());
    }
    let side = root
        .attribute("viewBox")
        .map(|view| {
            view.split([' ', ',', '\t', '\n', '\r'])
                .filter(|n| !n.is_empty())
        })
        .map(|numbers| {
            numbers
                .map(str::parse::<f64>)
                .collect::<Result<Vec<_>, _>>()
        });
    if !matches!(side, Some(Ok(box_)) if box_.len() == 4 && box_[2] > 0.0 && box_[2] == box_[3]) {
        return Err("the <svg> needs a square viewBox".into());
    }
    for node in doc.descendants() {
        if let Some(pi) = node.pi() {
            return Err(format!(
                "the processing instruction <?{}?> is not allowed",
                pi.target
            ));
        }
        let element = node.tag_name().name();
        if let Some(banned) = ["script", "foreignObject", "image", "style"]
            .into_iter()
            .find(|banned| element.eq_ignore_ascii_case(banned))
        {
            return Err(format!("<{banned}> is not allowed"));
        }
        for attribute in node.attributes() {
            check_attribute(attribute.name(), attribute.value())?;
        }
        if role != Icon::Library && node.is_element() {
            check_static(node)?;
        }
    }
    Ok(())
}

/// A 1.1 icon's element: one of [`ELEMENTS`] in the SVG namespace, with
/// [`ATTRIBUTES`] only (a `style` declaration counts as one).
fn check_static(node: roxmltree::Node) -> Result<(), String> {
    const SVG: &str = "http://www.w3.org/2000/svg";
    let tag = node.tag_name();
    if !ELEMENTS.contains(&tag.name()) || tag.namespace().is_some_and(|ns| ns != SVG) {
        return Err(format!(
            "<{}> is not allowed; an icon is static shapes: {}",
            tag.name(),
            ELEMENTS.join(", ")
        ));
    }
    for attribute in node.attributes() {
        let name = attribute.name();
        let foreign = attribute.namespace().is_some_and(|ns| {
            ![
                "http://www.w3.org/1999/xlink",
                "http://www.w3.org/XML/1998/namespace",
            ]
            .contains(&ns)
        });
        if foreign || !ATTRIBUTES.contains(&name) {
            return Err(format!("the attribute {name} is not allowed on an icon"));
        }
        let declarations: Vec<(&str, &str)> = match name {
            "style" => (attribute.value().split(';'))
                .filter_map(|declaration| declaration.split_once(':'))
                .map(|(property, value)| (property.trim(), value.trim()))
                .collect(),
            _ => vec![(name, attribute.value().trim())],
        };
        for (property, value) in declarations {
            if !ATTRIBUTES.contains(&property) {
                return Err(format!(
                    "the style property {property} is not allowed on an icon"
                ));
            }
            let reference = match property {
                "mask" | "clip-path" => value == "none" || local_url(value),
                "href" => local_id(value),
                _ => true,
            };
            if !reference {
                return Err(format!(
                    "{property}: {value} is not allowed; it is none or url(#id) of this file"
                ));
            }
        }
    }
    Ok(())
}

/// `url(#id)`, the id quoted or not: a reference within the file.
fn local_url(value: &str) -> bool {
    let Some(inner) = value.strip_prefix("url(").and_then(|v| v.strip_suffix(')')) else {
        return false;
    };
    let inner = inner.trim();
    let unquoted = ['"', '\'']
        .iter()
        .find_map(|q| inner.strip_prefix(*q)?.strip_suffix(*q));
    local_id(unquoted.unwrap_or(inner))
}

/// `#id`: letters, digits and `- _ . :`.
fn local_id(value: &str) -> bool {
    value.strip_prefix('#').is_some_and(|id| {
        !id.is_empty() && (id.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    })
}

/// One attribute: no event handler, nothing outside the file, no colour
/// but `currentColor`. A `style` attribute is checked declaration by
/// declaration.
fn check_attribute(name: &str, value: &str) -> Result<(), String> {
    let lower = value.to_ascii_lowercase();
    if name.to_ascii_lowercase().starts_with("on") {
        return Err(format!("the event attribute {name} is not allowed"));
    }
    if name == "href" && !value.trim_start().starts_with('#') {
        return Err("an href outside the file is not allowed".into());
    }
    if value.contains('\\') {
        return Err("a CSS escape is not allowed".into());
    }
    if lower.split("url(").skip(1).any(|rest| {
        !rest
            .trim_start()
            .trim_start_matches(['"', '\''])
            .starts_with('#')
    }) {
        return Err("a url() outside the file is not allowed".into());
    }
    let declarations: Vec<(&str, &str)> = if name == "style" {
        value
            .split(';')
            .filter_map(|declaration| declaration.split_once(':'))
            .collect()
    } else {
        vec![(name, value)]
    };
    for (property, colour) in declarations {
        let (property, colour) = (property.trim(), colour.trim());
        if COLOURS.contains(&property.to_ascii_lowercase().as_str())
            && !["currentcolor", "none"].contains(&colour.to_ascii_lowercase().as_str())
        {
            return Err(format!(
                "the colour {property}: {colour} is not allowed; use currentColor or none"
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">{body}</svg>"#)
    }

    fn refusal(text: &str) -> String {
        check_icon("icon.svg", text.as_bytes(), Icon::Library).unwrap_err()
    }

    #[test]
    fn a_monochrome_square_svg_passes() {
        let icon = r##"<?xml version="1.0" encoding="UTF-8"?>
<!-- a mark -->
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"
     viewBox="0,0,16,16" fill="none" stroke="currentColor" opacity="0.9">
  <title>Mark</title>
  <defs><clipPath id="c"><rect width="16" height="16"/></clipPath><path id="p" d="M1 1h4"/></defs>
  <g clip-path="url(#c)" style="fill: currentColor; fill-opacity: .5">
    <path d="M2 2h12v12H2z" fill="CurrentColor"/>
    <use xlink:href="#p"/>
  </g>
</svg>"##;
        check_icon("Icon.SVG", icon.as_bytes(), Icon::Library).unwrap();
        check_icon("Icon.SVG", icon.as_bytes(), Icon::Mark).unwrap();
        check_icon(
            "icon.svg",
            svg(r#"<path d="M0 0h1"/>"#).as_bytes(),
            Icon::Token,
        )
        .unwrap();
    }

    #[test]
    fn the_file_is_a_small_utf8_svg() {
        let ok = svg("");
        assert_eq!(
            check_icon("icon.png", ok.as_bytes(), Icon::Library).unwrap_err(),
            "the icon must be an .svg file"
        );
        let big = svg(&format!("<!--{}-->", "x".repeat(ICON_CAP)));
        assert_eq!(
            refusal(&big),
            format!("the icon is {} bytes; the limit is 32 KB", big.len())
        );
        assert_eq!(
            check_icon("icon.svg", b"<svg \xff/>", Icon::Library).unwrap_err(),
            "the icon is not UTF-8 text"
        );
        assert_eq!(
            refusal("<svg viewBox='0 0 1 1'>"),
            "the icon is not well-formed XML"
        );
        assert_eq!(
            refusal("<html viewBox='0 0 1 1'/>"),
            "the root element must be <svg>"
        );
    }

    #[test]
    fn a_token_icon_is_at_most_8_kb() {
        let at = |size: usize| {
            let pad = size - svg("").len() - "<!---->".len();
            let icon = svg(&format!("<!--{}-->", "x".repeat(pad)));
            assert_eq!(icon.len(), size);
            check_icon("t.svg", icon.as_bytes(), Icon::Token)
        };
        assert!(at(TOKEN_CAP).is_ok());
        assert_eq!(
            at(TOKEN_CAP + 1).unwrap_err(),
            "the icon is 8193 bytes; the limit is 8 KB for a token icon"
        );
    }

    #[test]
    fn a_1_1_icon_is_static_shapes() {
        let mark = |body: &str| check_icon("m.svg", svg(body).as_bytes(), Icon::Mark);
        for (body, message) in [
            (
                r#"<path d="M0 0h1"><animate attributeName="fill" to="red"/></path>"#,
                "<animate> is not allowed",
            ),
            (
                r#"<set attributeName="d" to="M0 0"/>"#,
                "<set> is not allowed",
            ),
            (r#"<filter id="f"/>"#, "<filter> is not allowed"),
            (r#"<text>USDC</text>"#, "<text> is not allowed"),
            (
                r#"<i:path xmlns:i="https://x.test/ns" d="M0 0"/>"#,
                "<path> is not allowed",
            ),
            (
                r#"<path d="M0 0" begin="0s"/>"#,
                "the attribute begin is not allowed",
            ),
            (
                r#"<path xmlns:i="https://x.test/ns" i:label="x" d="M0 0"/>"#,
                "the attribute label is not allowed",
            ),
            (
                r#"<path style="fill: currentColor; animation: spin 1s" d="M0 0"/>"#,
                "the style property animation is not allowed",
            ),
        ] {
            let error = mark(body).unwrap_err();
            assert!(error.starts_with(message), "{body}: {error}");
            // The Library rule of 1.0 releases stays as it was.
            let library = check_icon("m.svg", svg(body).as_bytes(), Icon::Library);
            assert!(library.is_ok() || !library.unwrap_err().starts_with(message));
        }
        mark(r##"<defs><linearGradient id="g"><stop offset="0" stop-color="currentColor" stop-opacity=".5"/></linearGradient></defs><g transform="scale(2)" fill-opacity=".5"><circle cx="1" cy="1" r="1" fill="currentColor"/><use href="#g"/></g>"##).unwrap();
    }

    #[test]
    fn a_1_1_mask_or_clip_is_a_reference_in_the_file() {
        let mark = |body: &str| check_icon("m.svg", svg(body).as_bytes(), Icon::Mark);
        for body in [
            r#"<path mask="image('https://x.test/a.png')" d="M0 0"/>"#,
            r#"<path style="mask: image-set('a.png' 1x)" d="M0 0"/>"#,
            r#"<path clip-path="cross-fade('a.png', 'b.png')" d="M0 0"/>"#,
            r#"<path mask="url(#m) image('a.png')" d="M0 0"/>"#,
            r#"<path style="clip-path: inset(1px)" d="M0 0"/>"#,
        ] {
            let error = mark(body).unwrap_err();
            assert!(error.contains("none or url(#id)"), "{body}: {error}");
        }
        for body in [
            r#"<path mask="url(#m)" clip-path="none" d="M0 0"/>"#,
            r#"<path style="mask: url('#m'); clip-path: url(#c)" d="M0 0"/>"#,
        ] {
            mark(body).unwrap();
        }
    }

    #[test]
    fn the_view_box_is_square() {
        for root in [
            "<svg/>",
            "<svg viewBox='0 0 24 12'/>",
            "<svg viewBox='0 0 0 0'/>",
            "<svg viewBox='0 0 24'/>",
            "<svg viewBox='0 0 a a'/>",
        ] {
            assert_eq!(refusal(root), "the <svg> needs a square viewBox", "{root}");
        }
    }

    #[test]
    fn declarations_are_refused() {
        for text in [
            r#"<!DOCTYPE svg><svg viewBox="0 0 1 1"/>"#,
            r#"<!doctype svg [<!ENTITY a "b">]><svg viewBox="0 0 1 1"/>"#,
        ] {
            assert_eq!(
                refusal(text),
                "DOCTYPE and ENTITY declarations are not allowed"
            );
        }
        assert_eq!(
            refusal(r#"<?xml-stylesheet href="https://x.test/a.css"?><svg viewBox="0 0 1 1"/>"#),
            "the processing instruction <?xml-stylesheet?> is not allowed"
        );
    }

    #[test]
    fn active_and_embedded_content_is_refused() {
        for (body, message) in [
            ("<script>alert(1)</script>", "<script> is not allowed"),
            ("<SCRIPT/>", "<script> is not allowed"),
            (
                r#"<h:script xmlns:h="http://www.w3.org/2000/svg"/>"#,
                "<script> is not allowed",
            ),
            ("<foreignObject/>", "<foreignObject> is not allowed"),
            (r##"<image href="#a"/>"##, "<image> is not allowed"),
            ("<style>path{fill:red}</style>", "<style> is not allowed"),
            (
                r#"<path onload="x()"/>"#,
                "the event attribute onload is not allowed",
            ),
            (
                r#"<path ONCLICK="x()"/>"#,
                "the event attribute ONCLICK is not allowed",
            ),
        ] {
            assert_eq!(refusal(&svg(body)), message, "{body}");
        }
    }

    #[test]
    fn nothing_outside_the_file_is_referenced() {
        for (body, message) in [
            (
                r#"<use href="https://x.test/a.svg#p"/>"#,
                "an href outside the file is not allowed",
            ),
            (
                r#"<a xmlns:x="http://www.w3.org/1999/xlink" x:href="javascript:x()"/>"#,
                "an href outside the file is not allowed",
            ),
            (
                r#"<g mask="url(https://x.test/m.svg)"/>"#,
                "a url() outside the file is not allowed",
            ),
            (
                r#"<g style="mask: URL( 'data:image/png,x')"/>"#,
                "a url() outside the file is not allowed",
            ),
            (
                r#"<g style="mask: \75rl(https://x.test)"/>"#,
                "a CSS escape is not allowed",
            ),
        ] {
            assert_eq!(refusal(&svg(body)), message, "{body}");
        }
    }

    #[test]
    fn only_current_color_draws() {
        for (body, message) in [
            (
                r#"<path fill="red"/>"#,
                "the colour fill: red is not allowed; use currentColor or none",
            ),
            (
                r##"<path stroke="#000"/>"##,
                "the colour stroke: #000 is not allowed; use currentColor or none",
            ),
            (
                r#"<g color="blue"/>"#,
                "the colour color: blue is not allowed; use currentColor or none",
            ),
            (
                r#"<stop stop-color="white"/>"#,
                "the colour stop-color: white is not allowed; use currentColor or none",
            ),
            (
                r#"<path style="opacity:.5;Fill: rgb(0,0,0)"/>"#,
                "the colour Fill: rgb(0,0,0) is not allowed; use currentColor or none",
            ),
            (
                r##"<path fill="url(#g)"/>"##,
                "the colour fill: url(#g) is not allowed; use currentColor or none",
            ),
            (
                r#"<path fill="&#114;ed"/>"#,
                "the colour fill: red is not allowed; use currentColor or none",
            ),
        ] {
            assert_eq!(refusal(&svg(body)), message, "{body}");
        }
    }
}
