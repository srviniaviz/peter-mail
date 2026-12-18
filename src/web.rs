//! Exibição de e-mails em HTML com o WebView2 do Windows (via wry), como uma
//! janela filha posicionada sobre a área de leitura.
//!
//! Segurança: JavaScript desligado, CSP sem conexões externas (imagens remotas só
//! quando o usuário pede), e qualquer clique em link abre no navegador padrão.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{NewWindowResponse, Rect, WebContext, WebView, WebViewBuilder};

pub struct HtmlView {
    data_dir: PathBuf,
    context: Option<WebContext>,
    view: Option<WebView>,
    loaded: Option<String>,
    visible: bool,
    bounds: [i32; 4],
    links: Arc<Mutex<Vec<String>>>,
    pub failed: Option<String>,
}

fn is_external(url: &str) -> bool {
    let u = url.to_ascii_lowercase();
    u.starts_with("http:") || u.starts_with("https:") || u.starts_with("mailto:") || u.starts_with("tel:")
}

impl HtmlView {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            context: None,
            view: None,
            loaded: None,
            visible: false,
            bounds: [0; 4],
            links: Arc::new(Mutex::new(Vec::new())),
            failed: None,
        }
    }

    /// Links clicados desde a última chamada.
    pub fn take_links(&self) -> Vec<String> {
        std::mem::take(&mut *self.links.lock().unwrap())
    }

    fn create(&mut self, frame: &eframe::Frame, rect: Rect) -> Result<(), String> {
        let ctx = self.context.get_or_insert_with(|| WebContext::new(Some(self.data_dir.clone())));
        let (l1, l2) = (self.links.clone(), self.links.clone());
        let view = WebViewBuilder::new_with_web_context(ctx)
            .with_bounds(rect)
            .with_javascript_disabled()
            .with_devtools(false)
            .with_clipboard(true)
            .with_autoplay(false)
            .with_hotkeys_zoom(true)
            .with_focused(false)
            .with_navigation_handler(move |url| {
                if is_external(&url) {
                    l1.lock().unwrap().push(url);
                    false
                } else {
                    true
                }
            })
            .with_new_window_req_handler(move |url, _| {
                if is_external(&url) {
                    l2.lock().unwrap().push(url);
                }
                NewWindowResponse::Deny
            })
            .build_as_child(frame)
            .map_err(|e| e.to_string())?;
        self.view = Some(view);
        Ok(())
    }

    /// Mostra `html` (identificado por `id`) no retângulo dado, em pixels físicos.
    pub fn show(&mut self, frame: &eframe::Frame, px: [f32; 4], id: &str, html: impl FnOnce() -> String) {
        if self.failed.is_some() {
            return;
        }
        let b = [px[0].round() as i32, px[1].round() as i32, px[2].round().max(1.0) as i32, px[3].round().max(1.0) as i32];
        let rect = Rect {
            position: PhysicalPosition::new(b[0], b[1]).into(),
            size: PhysicalSize::new(b[2] as u32, b[3] as u32).into(),
        };
        if self.view.is_none() {
            if let Err(e) = self.create(frame, rect) {
                self.failed = Some(e);
                return;
            }
            self.bounds = b;
            self.visible = true;
        }
        let Some(view) = &self.view else { return };
        if self.bounds != b {
            let _ = view.set_bounds(rect);
            self.bounds = b;
        }
        if self.loaded.as_deref() != Some(id) {
            let _ = view.load_html(&html());
            self.loaded = Some(id.to_string());
            // mantém o teclado com o app (atalhos continuam funcionando)
            let _ = view.focus_parent();
        }
        if !self.visible {
            let _ = view.set_visible(true);
            self.visible = true;
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            if let Some(v) = &self.view {
                let _ = v.set_visible(false);
            }
            self.visible = false;
        }
    }
}
