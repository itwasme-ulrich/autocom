//! Colors for autocom's own text (notices, timestamps, menus), set by the [theme] section.

use crate::ansi;
use crate::config::ThemeCfg;
use ratatui::style::{Color, Style};
use std::sync::RwLock;

#[derive(Clone)]
pub struct Theme {
    pub banner: String,
    pub notice: String,
    pub error: String,
    pub autobaud: String,
    pub timestamp: String,
    pub silence: String,
    pub sent: String,
    pub accent: Color,
}

static THEME: RwLock<Option<Theme>> = RwLock::new(None);

fn sgr(spec: &str, fallback: &str) -> String {
    ansi::parse_color_spec(spec).or_else(|_| ansi::parse_color_spec(fallback)).unwrap_or_default()
}

/// The foreground color of a spec, for the full-screen views.
fn color_of(spec: &str) -> Color {
    ansi::to_runs(&format!("{}x", sgr(spec, "cyan"))).first().and_then(|(_, st): &(String, Style)| st.fg).unwrap_or(Color::Cyan)
}

pub fn set(c: &ThemeCfg) {
    let d = ThemeCfg::default();
    let t = Theme {
        banner: sgr(&c.banner, &d.banner),
        notice: sgr(&c.notice, &d.notice),
        error: sgr(&c.error, &d.error),
        autobaud: sgr(&c.autobaud, &d.autobaud),
        timestamp: sgr(&c.timestamp, &d.timestamp),
        silence: sgr(&c.silence, &d.silence),
        sent: sgr(&c.sent, &d.sent),
        accent: color_of(&c.accent),
    };
    if let Ok(mut g) = THEME.write() {
        *g = Some(t);
    }
}

pub fn get() -> Theme {
    if let Ok(g) = THEME.read() {
        if let Some(t) = g.as_ref() {
            return t.clone();
        }
    }
    set(&ThemeCfg::default());
    THEME.read().ok().and_then(|g| g.clone()).expect("theme")
}
