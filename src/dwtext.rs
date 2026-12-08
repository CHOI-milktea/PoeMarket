//! 오버레이 글자를 DirectWrite로 — 브라우저와 같은 회색조 부드러운 글자, 세밀한 위치.
//! GDI(DrawText)는 글자를 픽셀 격자에 맞춰 작은 글자가 거칠고, ClearType은 어두운 배경에 색 테두리가 붙었다.
//! 그림은 지금처럼 GDI 메모리 DC에 그리고, 글자만 Direct2D DC 렌더 타깃으로 그 DC 위에 얹는다.
//! 만들지 못하면(None) 오버레이가 GDI로 물러난다.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;

/// 글자 한 번 그리기
pub struct Draw {
    pub text: String,
    /// 그릴 칸 (왼쪽 위 기준, 오른쪽 정렬이면 칸 오른쪽 끝에 맞춘다)
    pub rect: (i32, i32, i32, i32),
    pub size: f32,
    pub bold: bool,
    /// GDI COLORREF (0x00BBGGRR)
    pub color: u32,
    pub right: bool,
    pub wrap: bool,
}

pub struct Dw {
    dw: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    formats: RefCell<HashMap<(u32, bool), IDWriteTextFormat>>,
}

impl Dw {
    pub fn new() -> Option<Dw> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                // CPU로만 그린다: 그래픽 카드로 그리면 드라이버가 재시작될 때(게임 중 오류·절전 복귀) 렌더 타깃이 망가져
                // 다시 켤 때까지 GDI 글자로 남는다. 결과 픽셀은 같다 (오버레이 화면 8가지 픽셀 단위 비교)
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                // 96으로 두면 좌표·글자 크기가 픽셀 그대로 (배율은 부르는 쪽이 글자 크기에 이미 곱했다)
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = d2d.CreateDCRenderTarget(&props).ok()?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Some(Dw { dw, rt, formats: RefCell::new(HashMap::new()) })
        }
    }

    fn format(&self, size: f32, bold: bool) -> Option<IDWriteTextFormat> {
        let key = ((size * 100.0).round() as u32, bold);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Some(f.clone());
        }
        let weight = if bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let f = unsafe {
            self.dw
                .CreateTextFormat(w!("맑은 고딕"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("ko-kr"))
                .ok()?
        };
        self.formats.borrow_mut().insert(key, f.clone());
        Some(f)
    }

    fn layout(&self, text: &str, size: f32, bold: bool, max_w: f32, wrap: bool, right: bool) -> Option<IDWriteTextLayout> {
        let fmt = self.format(size, bold)?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let l = self.dw.CreateTextLayout(&wide, &fmt, max_w.max(1.0), 100_000.0).ok()?;
            let _ = l.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
            let _ = l.SetTextAlignment(if right { DWRITE_TEXT_ALIGNMENT_TRAILING } else { DWRITE_TEXT_ALIGNMENT_LEADING });
            Some(l)
        }
    }

    /// 글자 크기 (너비, 높이) — 픽셀, 올림
    pub fn measure(&self, text: &str, size: f32, bold: bool, wrap: Option<i32>) -> Option<(i32, i32)> {
        let l = self.layout(text, size, bold, wrap.map_or(100_000.0, |w| w as f32), wrap.is_some(), false)?;
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe { l.GetMetrics(&mut m).ok()? };
        Some((m.widthIncludingTrailingWhitespace.ceil() as i32, m.height.ceil() as i32))
    }

    /// 메모리 DC(w×h) 위에 글자들을 한 번에 그린다
    pub fn draw(&self, hdc: *mut std::ffi::c_void, w: i32, h: i32, items: &[Draw]) -> bool {
        unsafe {
            let rc = RECT { left: 0, top: 0, right: w, bottom: h };
            if self.rt.BindDC(HDC(hdc), &rc).is_err() {
                return false;
            }
            self.rt.BeginDraw();
            for it in items {
                let (l, t, r, b) = it.rect;
                let Some(layout) = self.layout(&it.text, it.size, it.bold, (r - l) as f32, it.wrap, it.right) else { continue };
                let _ = b;
                let c = it.color;
                let color = D2D1_COLOR_F {
                    r: (c & 0xFF) as f32 / 255.0,
                    g: ((c >> 8) & 0xFF) as f32 / 255.0,
                    b: ((c >> 16) & 0xFF) as f32 / 255.0,
                    a: 1.0,
                };
                let Ok(brush) = self.rt.CreateSolidColorBrush(&color, None) else { continue };
                self.rt.DrawTextLayout(D2D_POINT_2F { x: l as f32, y: t as f32 }, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            self.rt.EndDraw(None, None).is_ok()
        }
    }
}

#[allow(dead_code)]
fn _unused(_: PCWSTR) {}
