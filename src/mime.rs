//! Leitura do corpo das mensagens (texto, HTML, anexos, prévia) e montagem do
//! HTML das mensagens enviadas com formatação.

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use mail_parser::{MessageParser, MimeHeaders, PartType};

pub struct Parsed {
    pub text: String,
    /// HTML original da mensagem (com imagens embutidas já resolvidas), se houver.
    pub html: Option<String>,
    pub attachments: Vec<(String, Vec<u8>)>,
}

pub fn parse_body(raw: &[u8]) -> Parsed {
    let Some(p) = MessageParser::default().parse(raw) else {
        return Parsed { text: String::from_utf8_lossy(raw).into_owned(), html: None, attachments: Vec::new() };
    };
    let text = p.body_text(0).map(|c| c.into_owned()).unwrap_or_default();

    // só consideramos HTML quando a mensagem realmente tem uma parte text/html
    let mut html = p.html_part(0).and_then(|part| match &part.body {
        PartType::Html(h) => Some(h.to_string()),
        _ => None,
    });

    // imagens embutidas (cid:) viram data: URIs
    let mut used_cids = Vec::new();
    if let Some(h) = html.as_mut() {
        for part in &p.parts {
            let (Some(cid), PartType::Binary(data) | PartType::InlineBinary(data)) = (part.content_id(), &part.body) else {
                continue;
            };
            let cid = cid.trim_matches(['<', '>']);
            let needle = format!("cid:{cid}");
            if !h.contains(&needle) {
                continue;
            }
            let ct = part
                .content_type()
                .map(|c| format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")))
                .unwrap_or_else(|| "application/octet-stream".into());
            *h = h.replace(&needle, &format!("data:{ct};base64,{}", B64.encode(data)));
            used_cids.push(cid.to_string());
        }
    }

    let attachments = p
        .attachments()
        .filter(|a| a.content_id().map(|c| !used_cids.iter().any(|u| u == c.trim_matches(['<', '>']))).unwrap_or(true))
        .map(|a| (a.attachment_name().unwrap_or("anexo").to_string(), a.contents().to_vec()))
        .collect();
    Parsed { text: clean_text(&text), html, attachments }
}

/// Normaliza quebras de linha e remove sequências de linhas em branco.
pub fn clean_text(s: &str) -> String {
    let s = s.replace("\r\n", "\n").replace('\u{a0}', " ").replace('\u{200c}', "");
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.lines() {
        let l = line.trim_end();
        if l.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(l);
        out.push('\n');
    }
    out.trim().to_string()
}

/// Primeira linha "útil" do texto, para a prévia na lista.
pub fn snippet(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('>') {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&l.split_whitespace().collect::<Vec<_>>().join(" "));
        if out.chars().count() > 160 {
            break;
        }
    }
    out.chars().take(160).collect()
}

/// Página que o leitor HTML exibe: o e-mail original, protegido por CSP
/// (sem scripts; imagens remotas só quando o usuário permite).
pub fn reader_page(html: &str, allow_remote: bool) -> String {
    let remote = if allow_remote { " https: http:" } else { "" };
    let csp = format!(
        "default-src 'none'; img-src data: cid:{remote}; style-src 'unsafe-inline'{remote}; font-src data:{remote}; media-src data:{remote}"
    );
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">\
         <meta name=\"referrer\" content=\"no-referrer\">\
         <style>html{{background:#fff}}body{{margin:0;padding:20px 24px;font-family:'Segoe UI',sans-serif;font-size:15px;color:#1A1714;overflow-wrap:anywhere}}\
         img{{max-width:100%;height:auto}}a{{color:#B83A0B}}blockquote{{border-left:3px solid #ddd;margin:0;padding-left:12px;color:#555}}</style>\
         </head><body>{html}</body></html>"
    )
}

/// Texto com marcações simples (**negrito**, *itálico*, listas, [links](url))
/// convertido para HTML, preservando as quebras de linha.
pub fn markdown_to_html(text: &str) -> String {
    use pulldown_cmark::{html, Event, Options, Parser};
    let parser = Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH).map(|e| match e {
        Event::SoftBreak => Event::HardBreak,
        // HTML digitado pelo usuário vira texto, não marcação
        Event::Html(h) | Event::InlineHtml(h) => Event::Text(h),
        e => e,
    });
    let mut body = String::new();
    html::push_html(&mut body, parser);
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"></head>\
         <body style=\"font-family:Georgia,serif;font-size:15px;line-height:1.5;color:#1A1714\">{body}</body></html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_basico() {
        let h = markdown_to_html("Olá **mundo**\nlinha 2\n\n- um\n- dois\n\n<script>x</script>");
        assert!(h.contains("<strong>mundo</strong>"));
        assert!(h.contains("<br />"));
        assert!(h.contains("<li>um</li>"));
        assert!(!h.contains("<script>"));
    }

    #[test]
    fn html_com_imagem_embutida() {
        let raw = b"From: a@b.c\r\nTo: d@e.f\r\nSubject: t\r\nMIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=\"X\"\r\n\r\n--X\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>oi <img src=\"cid:img1\"></p>\r\n--X\r\nContent-Type: image/png\r\nContent-ID: <img1>\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: inline\r\n\r\niVBORw0KGgo=\r\n--X--\r\n";
        let p = parse_body(raw);
        let h = p.html.unwrap();
        assert!(h.contains("data:image/png;base64,"), "{h}");
        assert!(p.attachments.is_empty());
        assert!(p.text.contains("oi"));
    }

    #[test]
    fn texto_puro_nao_tem_html() {
        let p = parse_body(b"From: a@b.c\r\nSubject: t\r\n\r\nso texto\r\n");
        assert!(p.html.is_none());
    }
}
