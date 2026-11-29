//! The comparison page (demo.rs) natively, for development:
//!
//!   cargo run -p huntaway-markdown --example page [-- --doc prose|code|more]
//!
//! With `--features screenshot`, `-- --doc <doc> --screenshot <out.png> [--size 808x1700]` draws it offscreen and saves
//! it instead of opening a window.

use std::borrow::Cow;

use gpui::{App, AssetSource, SharedString};

/// The app's fonts (rust/ui's), which the page needs beside the crate's own.
static APP_FONTS: &[&[u8]] = &[
    include_bytes!("../../widgets/assets/fonts/LiberationSans-Regular.ttf"),
    include_bytes!("../../widgets/assets/fonts/LiberationSans-Bold.ttf"),
    include_bytes!("../../widgets/assets/fonts/JetBrainsMonoNerdFont-Regular.ttf"),
];

struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(huntaway_markdown::asset(path))
    }
    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

fn load_fonts(cx: &App) -> anyhow::Result<()> {
    cx.text_system()
        .add_fonts(APP_FONTS.iter().map(|b| Cow::Borrowed(*b)).collect())?;
    huntaway_markdown::load_fonts(cx)
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let mut doc = "prose".to_string();
    let mut out = None;
    let mut size = (808., 1700.);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .ok_or_else(|| anyhow::anyhow!("{arg} needs a value"))
        };
        match arg.as_str() {
            "--doc" => doc = value()?,
            "--screenshot" => out = Some(value()?),
            "--size" => {
                let v = value()?;
                let (w, h) = v
                    .split_once('x')
                    .ok_or_else(|| anyhow::anyhow!("--size is <w>x<h>"))?;
                size = (w.parse()?, h.parse()?);
            }
            other => anyhow::bail!("unknown argument {other}"),
        }
    }
    if let Some(out) = out {
        return screenshot(&doc, &out, size);
    }
    open(doc, size)
}

#[cfg(not(target_family = "wasm"))]
fn open(doc: String, size: (f32, f32)) -> anyhow::Result<()> {
    use gpui::{AppContext as _, Bounds, WindowBounds, WindowOptions, px};
    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx| {
            load_fonts(cx).expect("fonts");
            huntaway_markdown::init(cx);
            let bounds = Bounds::centered(None, gpui::size(px(size.0), px(size.1)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| huntaway_markdown::demo::DemoPage::new(&doc, cx)),
            )
            .expect("a window");
            cx.activate(true);
        });
    Ok(())
}

#[cfg(feature = "screenshot")]
fn screenshot(doc: &str, out: &str, size: (f32, f32)) -> anyhow::Result<()> {
    use gpui::{AppContext as _, PlatformHeadlessRenderer, px};
    use std::sync::Arc;

    let text_system = Arc::new(gpui_wgpu::CosmicTextSystem::new_without_system_fonts(
        huntaway_markdown::style::SANS,
    ));
    let mut cx = gpui::HeadlessAppContext::with_platform(text_system, Arc::new(Assets), || {
        Ok(Some(
            Box::new(gpui_wgpu::WgpuHeadlessRenderer::new()?) as Box<dyn PlatformHeadlessRenderer>
        ))
    });
    cx.update(|cx| load_fonts(cx))?;
    let doc = doc.to_string();
    let window = cx.open_window(gpui::size(px(size.0), px(size.1)), move |_, cx| {
        cx.new(|cx| huntaway_markdown::demo::DemoPage::new(&doc, cx))
    })?;
    cx.simulate_window_scale_factor_change(window.into(), 1.);
    cx.allow_parking();
    for _ in 0..4 {
        cx.run_until_parked();
        cx.update_window(window.into(), |_, window, _| window.refresh())?;
    }
    let image = cx.capture_screenshot(window.into())?;
    image.save(out)?;
    println!("saved {out} ({}x{})", image.width(), image.height());
    Ok(())
}

#[cfg(not(feature = "screenshot"))]
fn screenshot(_: &str, _: &str, _: (f32, f32)) -> anyhow::Result<()> {
    anyhow::bail!(
        "--screenshot needs the screenshot feature: cargo run -p huntaway-markdown --example page --features screenshot -- …"
    )
}
