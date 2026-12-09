//! G4.3: Mermaid diagrams on a guide's page, drawn by the page's own mermaid.js (apps/web's `task/mermaid.ts`): the
//! library (`mermaid.min.js`, which build.sh copies beside the wasm) loaded when the first diagram asks, the diagram
//! rendered with `securityLevel: "strict"`, its SVG written out as XML, and drawn as an image by the browser onto a
//! canvas at the screen's scale, whose PNG huntaway-ui shows ([`huntaway_ui::learning::set_mermaid`]). The browser
//! draws the labels (HTML in `foreignObject`), which a Rust SVG renderer wouldn't.

use std::cell::RefCell;
use std::rc::Rc;

use futures::future::{LocalBoxFuture, Shared};
use futures::{FutureExt, TryFutureExt};
use js_sys::{Function, Object, Promise, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

type Loaded = Shared<LocalBoxFuture<'static, Result<JsValue, String>>>;

thread_local! {
    static LIBRARY: RefCell<Option<Loaded>> = const { RefCell::new(None) };
    static RENDERS: RefCell<u32> = const { RefCell::new(0) };
}

fn js_err(e: JsValue) -> String {
    e.as_string()
        .or_else(|| {
            Reflect::get(&e, &"message".into())
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_else(|| "Mermaid failed".into())
}

/// `window.mermaid`, the script loaded and initialised the first time.
fn library() -> Loaded {
    LIBRARY.with(|l| {
        l.borrow_mut()
            .get_or_insert_with(|| {
                async {
                    let window = web_sys::window().ok_or("no window")?;
                    let document = window.document().ok_or("no document")?;
                    let script: web_sys::HtmlScriptElement = document
                        .create_element("script")
                        .map_err(js_err)?
                        .unchecked_into();
                    script.set_src("/mermaid.min.js");
                    let loaded = Promise::new(&mut |resolve, reject| {
                        script.set_onload(Some(&resolve));
                        script.set_onerror(Some(&reject));
                    });
                    document
                        .body()
                        .ok_or("no body")?
                        .append_child(&script)
                        .map_err(js_err)?;
                    JsFuture::from(loaded)
                        .await
                        .map_err(|_| "mermaid.min.js didn't load".to_string())?;
                    let mermaid = Reflect::get(&window, &"mermaid".into()).map_err(js_err)?;
                    let options = Object::new();
                    for (k, v) in [
                        ("startOnLoad", JsValue::FALSE),
                        ("theme", "dark".into()),
                        ("securityLevel", "strict".into()),
                        (
                            "fontFamily",
                            "Inter, ui-sans-serif, system-ui, sans-serif".into(),
                        ),
                    ] {
                        Reflect::set(&options, &k.into(), &v).map_err(js_err)?;
                    }
                    let init: Function = Reflect::get(&mermaid, &"initialize".into())
                        .map_err(js_err)?
                        .unchecked_into();
                    init.call1(&mermaid, &options).map_err(js_err)?;
                    Ok(mermaid)
                }
                .boxed_local()
                .shared()
            })
            .clone()
    })
}

/// Mermaid writes labels' HTML as HTML (`<br>`), which isn't XML: read as HTML and written out again as XML (`asXml`).
fn as_xml(svg: &str) -> String {
    let parsed = web_sys::DomParser::new()
        .ok()
        .and_then(|p| {
            p.parse_from_string(svg, web_sys::SupportedType::TextHtml)
                .ok()
        })
        .and_then(|d| d.query_selector("svg").ok().flatten());
    match (parsed, web_sys::XmlSerializer::new().ok()) {
        (Some(root), Some(s)) => s
            .serialize_to_string(&root)
            .unwrap_or_else(|_| svg.to_owned()),
        _ => svg.to_owned(),
    }
}

/// The width and height of an SVG's viewBox.
fn view_box(svg: &str) -> Option<(f32, f32)> {
    let at = svg.find("viewBox=\"")? + 9;
    let rest = &svg[at..];
    let nums: Vec<f32> = rest[..rest.find('"')?]
        .split([' ', ','])
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    (nums.len() == 4).then(|| (nums[2], nums[3]))
}

/// The diagram of `source` as a PNG at the screen's scale, with its size in CSS pixels.
async fn render(source: String) -> Result<(Vec<u8>, f32, f32), String> {
    raster(svg(source).await?).await
}

/// The diagram of `source` as Mermaid draws it (`renderMermaid`): its SVG, written out as XML.
async fn svg(source: String) -> Result<String, String> {
    let mermaid = library().await?;
    let n = RENDERS.with(|r| {
        *r.borrow_mut() += 1;
        *r.borrow()
    });
    let id = format!("ia-mermaid-{n}");
    let render: Function = Reflect::get(&mermaid, &"render".into())
        .map_err(js_err)?
        .unchecked_into();
    let drawn = render
        .call2(&mermaid, &id.clone().into(), &source.into())
        .map_err(js_err)?;
    let drawn = JsFuture::from(Promise::from(drawn)).await;
    // Mermaid can leave these behind after a failed render.
    if let Some(d) = web_sys::window().and_then(|w| w.document()) {
        for el in [
            d.get_element_by_id(&id),
            d.get_element_by_id(&format!("d{id}")),
        ]
        .into_iter()
        .flatten()
        {
            el.remove();
        }
    }
    let drawn = drawn.map_err(js_err)?;
    let svg = Reflect::get(&drawn, &"svg".into())
        .ok()
        .and_then(|s| s.as_string())
        .ok_or("Mermaid gave no SVG")?;
    Ok(as_xml(&svg))
}

/// An SVG drawn as an image (so it can't run anything) onto a canvas at the screen's scale: its PNG, and its size in CSS
/// pixels.
async fn raster(svg: String) -> Result<(Vec<u8>, f32, f32), String> {
    let (w, h) = view_box(&svg).ok_or("the diagram has no size")?;
    let window = web_sys::window().ok_or("no window")?;
    // After the next frame: what the SVG alone gives (the diagram's place, the page's image of it) is drawn first.
    let frame = Promise::new(&mut |resolve, _| {
        let _ = window.request_animation_frame(&resolve);
    });
    let _ = JsFuture::from(frame).await;
    let scale = window.device_pixel_ratio().max(1.) as f32;
    // Drawn as an image (so it can't run anything), onto a canvas.
    let image = web_sys::HtmlImageElement::new().map_err(js_err)?;
    let loaded = Promise::new(&mut |resolve, reject| {
        image.set_onload(Some(&resolve));
        image.set_onerror(Some(&reject));
    });
    image.set_src(&format!(
        "data:image/svg+xml;charset=utf-8,{}",
        String::from(js_sys::encode_uri_component(&svg))
    ));
    JsFuture::from(loaded)
        .await
        .map_err(|_| "the diagram's image didn't load".to_string())?;
    let document = window.document().ok_or("no document")?;
    let canvas: web_sys::HtmlCanvasElement = document
        .create_element("canvas")
        .map_err(js_err)?
        .unchecked_into();
    canvas.set_width((w * scale).ceil() as u32);
    canvas.set_height((h * scale).ceil() as u32);
    let ctx: web_sys::CanvasRenderingContext2d = canvas
        .get_context("2d")
        .map_err(js_err)?
        .ok_or("no 2d context")?
        .unchecked_into();
    ctx.draw_image_with_html_image_element_and_dw_and_dh(
        &image,
        0.,
        0.,
        f64::from(w * scale),
        f64::from(h * scale),
    )
    .map_err(js_err)?;
    let url = canvas.to_data_url_with_type("image/png").map_err(js_err)?;
    let b64 = url.split_once(',').map(|(_, b)| b).ok_or("no PNG")?;
    let bytes = window.atob(b64).map_err(js_err)?;
    let png: Vec<u8> = bytes.chars().map(|c| c as u32 as u8).collect();
    Ok((png, w, h))
}

/// A plan with its diagrams baked in (`withPlanDiagrams`), for its download: each `<ia-diagram>`'s Mermaid as an image,
/// or its error with its source, so it reads without the board or a network connection.
async fn bake(html: String) -> Result<String, String> {
    let parsed = web_sys::DomParser::new()
        .map_err(js_err)?
        .parse_from_string(&html, web_sys::SupportedType::TextHtml)
        .map_err(js_err)?;
    let pres = parsed
        .query_selector_all("ia-diagram > pre")
        .map_err(js_err)?;
    for i in 0..pres.length() {
        let Some(pre) = pres
            .get(i)
            .and_then(|n| n.dyn_into::<web_sys::Element>().ok())
        else {
            continue;
        };
        let Some(host) = pre.parent_element() else {
            continue;
        };
        match svg(pre.text_content().unwrap_or_default()).await {
            Ok(svg) => {
                let img = parsed.create_element("img").map_err(js_err)?;
                let alt = host
                    .get_attribute("title")
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| "Diagram".into());
                let _ = img.set_attribute("alt", &alt);
                let _ = img.set_attribute("src", &diagram_image(&svg));
                let mut style = "width: 100%;".to_owned();
                if let Some((w, _)) = view_box(&svg) {
                    style.push_str(&format!(" max-width: {w}px;"));
                }
                let _ = img.set_attribute("style", &style);
                host.replace_children_with_node_1(&img);
            }
            Err(e) => {
                let error = parsed.create_element("div").map_err(js_err)?;
                error.set_class_name("ia-diagram-error");
                error.set_text_content(Some(&format!("Mermaid: {e}")));
                let _ = pre.replace_with_with_node_1(&error);
                let _ = error.append_child(&pre);
            }
        }
    }
    let root = parsed.document_element().ok_or("no document")?;
    Ok(format!("<!doctype html>\n{}", root.outer_html()))
}

/// An SVG as an image's address (`diagramImage`).
fn diagram_image(svg: &str) -> String {
    format!(
        "data:image/svg+xml;charset=utf-8,{}",
        String::from(js_sys::encode_uri_component(svg))
    )
}

/// Has huntaway-ui draw Mermaid diagrams with the page's mermaid.js.
pub fn install() {
    huntaway_ui::learning::set_mermaid(Rc::new(|source| {
        render(source).map_err(|e| e.to_string()).boxed_local()
    }));
    huntaway_ui::documents::set_mermaid(huntaway_ui::documents::Mermaid {
        svg: Rc::new(|source| svg(source).boxed_local()),
        raster: Rc::new(|svg| raster(svg).boxed_local()),
        bake: Rc::new(|html| bake(html).boxed_local()),
    });
}
