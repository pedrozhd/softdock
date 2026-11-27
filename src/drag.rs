//! Arrastar ícones do dock para reordenar, fixar (soltar um app aberto entre os fixados)
//! ou desafixar (soltar um fixado bem acima do dock), com os outros abrindo espaço animados.
//! O botão do lançador e o que vier depois dele não se movem, e nada é solto depois dele.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl, RegisterDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_MOUSE, ReleaseCapture, SendInput, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VK_LBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow};
use windows::core::{Ref, Result, implement};

use crate::apps::{self, App};
use crate::render::{self, Slot};

/// Constante de tempo (s) com que os ícones deslizam até o lugar novo.
const SETTLE: f32 = 0.05;
/// Tempo parado sobre um ícone, arrastando algo de outro app, até a janela dele vir para frente.
const SPRING: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct Drag {
    /// Ícone sob um arrasto de fora: (key, desde quando, já trouxe a janela).
    spring: Option<(String, Instant, bool)>,
    press: Option<Press>,
    /// Deslocamento visual de cada app (key) em relação ao lugar no layout; cai até zero.
    offsets: Vec<(String, f32)>,
    last: Option<Instant>,
}

struct Press {
    key: String,
    x: f32,
    y: f32,
    /// Distância do clique ao centro do ícone.
    grab: f32,
    /// Já virou arrasto (o mouse andou alguns px).
    active: bool,
    /// Índice inicial: para onde volta um app aberto que não foi fixado.
    home: usize,
    was_pinned: bool,
    /// O app fora do dock (arrastado para cima para desafixar).
    held: Option<App>,
}

enum Spot {
    Out,
    At(usize, bool),
}

impl Drag {
    /// Botão pressionado sobre um app (o dock não atualiza a lista nem esconde enquanto isso).
    pub fn busy(&self) -> bool {
        self.press.is_some()
    }
}

/// Avança a espera sobre o ícone `over`; true no tique em que a janela deve vir para frente
/// (uma vez por ícone; outro ícone recomeça a espera).
fn spring_step(state: &mut Option<(String, Instant, bool)>, over: Option<String>, now: Instant) -> bool {
    let Some(key) = over else {
        *state = None;
        return false;
    };
    match state {
        Some((k, since, fired)) if *k == key => {
            let fire = !*fired && now.duration_since(*since) >= SPRING;
            *fired |= fire;
            fire
        }
        _ => {
            *state = Some((key, now, false));
            false
        }
    }
}

impl crate::Dock {
    /// Arrasto vindo de outro app (ex.: um arquivo do Explorador) parado sobre o ícone de um app
    /// aberto: traz a janela dele para frente para soltar nela, como a barra de tarefas do Windows.
    /// Fica no tique do dock porque, durante o arrasto, o mouse é do app de origem e o dock não
    /// recebe WM_MOUSEMOVE.
    pub(crate) fn spring_tick(&mut self) {
        let over = self.spring_over();
        if !spring_step(&mut self.drag.spring, over.as_ref().map(|o| o.0.clone()), Instant::now()) {
            return;
        }
        let Some((_, windows)) = over else { return };
        unsafe {
            if windows.contains(&GetForegroundWindow()) {
                return;
            }
            // Sem ter recebido a última entrada, o Windows nega o SetForegroundWindow (a janela só
            // pisca na barra); uma entrada de mouse vazia nossa libera, e não mexe no arrasto.
            let nop = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
            SendInput(&[nop], size_of::<INPUT>() as i32);
        }
        // shortcut: com várias janelas vem a mais recente; escolher qual pediria a prévia no arrasto.
        apps::focus_window(apps::front_window(&windows));
    }

    /// App aberto sob o cursor com o botão esquerdo apertado fora do dock: (key, janelas).
    fn spring_over(&self) -> Option<(String, Vec<HWND>)> {
        if self.drag.busy() || !self.mouse_over() {
            return None;
        }
        let mut pt = POINT::default();
        unsafe {
            if GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000 == 0 {
                return None;
            }
            GetCursorPos(&mut pt).ok()?;
        }
        let app = self.apps.get(self.hit((pt.x - self.pos.x) as f32)?)?;
        (!app.windows.is_empty()).then(|| (app.key.clone(), app.windows.clone()))
    }
}

/// Alvo de arrasto do dock: só troca o cursor de "proibido" pelo de atalho sobre um app aberto,
/// onde parar traz a janela dele (`spring_tick`). Soltar no dock não faz nada.
#[implement(IDropTarget)]
struct Target(HWND);

impl Target {
    fn over(&self, effect: *mut DROPEFFECT) -> Result<()> {
        let open = crate::with_dock(self.0, |d| d.spring_over().is_some()).unwrap_or(false);
        unsafe {
            // Só entre os efeitos que a origem permite; nunca MOVE, que a faria apagar o arquivo.
            let allowed = (*effect).0;
            *effect = match open {
                true if allowed & DROPEFFECT_LINK.0 != 0 => DROPEFFECT_LINK,
                true if allowed & DROPEFFECT_COPY.0 != 0 => DROPEFFECT_COPY,
                _ => DROPEFFECT_NONE,
            };
        }
        Ok(())
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, _: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.over(effect)
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        self.over(effect)
    }

    fn DragLeave(&self) -> Result<()> {
        Ok(())
    }

    fn Drop(&self, _: Ref<IDataObject>, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe { *effect = DROPEFFECT_NONE };
        Ok(())
    }
}

/// Registra a janela do dock como alvo de arrasto (precisa do OleInitialize na thread).
pub(crate) fn register_drop(hwnd: HWND) {
    let target: IDropTarget = Target(hwnd).into();
    let _ = unsafe { RegisterDragDrop(hwnd, &target) };
}

/// Índice do lançador: só o que vem antes dele se arrasta.
fn end(apps: &[App]) -> usize {
    apps.iter().position(|a| a.source == apps::START).unwrap_or(apps.len())
}

impl crate::Dock {
    /// Slots como são desenhados: com o deslize dos ícones e o arrastado seguindo o mouse.
    pub(crate) fn shown_slots(&self) -> Vec<Slot> {
        let mut slots = self.slots();
        let press = self.drag.press.as_ref().filter(|p| p.active);
        for (s, a) in slots.iter_mut().zip(&self.apps) {
            match press {
                Some(p) if p.key == a.key => s.dx = self.mx - p.grab - s.size / 2.0 - s.x,
                _ => {
                    if let Some(o) = self.drag.offsets.iter().find(|o| o.0 == a.key) {
                        s.x += o.1;
                    }
                }
            }
        }
        slots
    }

    /// Muda a lista e anima os ícones da posição em que estavam até a nova.
    fn reflow(&mut self, f: impl FnOnce(&mut Self)) {
        let before: Vec<(String, f32)> = self
            .apps
            .iter()
            .zip(self.shown_slots())
            .map(|(a, s)| (a.key.clone(), s.x + s.dx))
            .collect();
        f(self);
        self.drag.offsets = self
            .apps
            .iter()
            .zip(self.slots())
            .filter_map(|(a, s)| {
                let (_, x) = before.iter().find(|b| b.0 == a.key)?;
                Some((a.key.clone(), x - s.x)).filter(|o| o.1.abs() > 0.3)
            })
            .collect();
        self.drag.last = Some(Instant::now());
        self.start_anim();
    }

    /// Um quadro do deslize; true enquanto algum ícone ainda está chegando.
    pub(crate) fn drag_step(&mut self) -> bool {
        let now = Instant::now();
        let dt = self.drag.last.map_or(0.0, |t| (now - t).as_secs_f32());
        self.drag.last = Some(now);
        let k = (-dt / SETTLE).exp();
        self.drag.offsets.retain_mut(|o| {
            o.1 *= k;
            o.1.abs() > 0.3
        });
        !self.drag.offsets.is_empty()
    }

    pub(crate) fn drag_down(&mut self, x: f32, y: f32) {
        let Some(i) = self.hit(x).filter(|&i| i < end(&self.apps)) else { return };
        let Some(s) = self.slots().into_iter().nth(i) else { return };
        self.drag.press = Some(Press {
            key: self.apps[i].key.clone(),
            x,
            y,
            grab: x - (s.x + s.size / 2.0),
            active: false,
            home: i,
            was_pinned: self.apps[i].pinned,
            held: None,
        });
        unsafe { SetCapture(self.hwnd) };
    }

    pub(crate) fn drag_move(&mut self, x: f32, y: f32) {
        let gap = self.m.gap;
        let Some(p) = &mut self.drag.press else { return };
        if !p.active {
            if (x - p.x).abs().max((y - p.y).abs()) < gap / 2.0 {
                return;
            }
            p.active = true;
        }
        let key = p.key.clone();
        match self.spot(x, y) {
            Spot::Out => {
                let Some(i) = self.apps.iter().position(|a| a.key == key) else { return };
                self.reflow(|d| {
                    let app = d.apps.remove(i);
                    if let Some(p) = &mut d.drag.press {
                        p.held = Some(app);
                    }
                });
            }
            Spot::At(k, pin) => {
                let i = self.apps.iter().position(|a| a.key == key);
                if i.is_some_and(|i| i == k && self.apps[i].pinned == pin) {
                    return;
                }
                self.reflow(|d| {
                    let Some(p) = &mut d.drag.press else { return };
                    let mut app = match i {
                        Some(i) => d.apps.remove(i),
                        None => match p.held.take() {
                            Some(a) => a,
                            None => return,
                        },
                    };
                    app.pinned = pin;
                    d.apps.insert(k.min(d.apps.len()), app);
                });
            }
        }
    }

    /// Onde o app arrastado deve ficar com o mouse em (x, y).
    fn spot(&self, x: f32, y: f32) -> Spot {
        let Some(p) = &self.drag.press else { return Spot::Out };
        let slots = self.slots();
        let top = render::box_rect(&slots, &self.m, self.pixmap.height() as f32).map_or(0.0, |r| r.1 as f32);
        if p.was_pinned && y < top - self.m.base * 1.5 {
            return Spot::Out;
        }
        let cx = x - p.grab;
        let n = end(&self.apps);
        let mut k = 0;
        let mut last_right = None;
        for (a, s) in self.apps[..n].iter().zip(&slots) {
            if a.pinned && a.key != p.key {
                k += (s.x + s.size / 2.0 < cx) as usize;
                last_right = Some(s.x + s.size);
            }
        }
        if p.was_pinned {
            return Spot::At(k, true);
        }
        // App aberto: fixa se for levado até perto dos fixados; senão volta ao lugar.
        let bound = match last_right {
            Some(r) => r + (self.m.gap + self.m.base) / 2.0,
            None => slots.first().map_or(0.0, |s| s.x),
        };
        if cx < bound { Spot::At(k, true) } else { Spot::At(p.home, false) }
    }

    /// Botão solto (ou captura perdida). Retorna true se foi um arrasto (não um clique).
    pub(crate) fn drag_up(&mut self) -> bool {
        let Some(active) = self.drag.press.as_ref().map(|p| p.active) else { return false };
        if active {
            self.reflow(|d| {
                let Some(p) = d.drag.press.take() else { return };
                let gone = p.held.as_ref().map(|a| a.source.clone());
                // Desafixado: se estiver aberto, continua na seção dos abertos.
                if let Some(mut app) = p.held {
                    if !app.windows.is_empty() {
                        app.pinned = false;
                        let at = d.apps.iter().filter(|a| a.pinned && a.source != apps::START).count();
                        d.apps.insert(at, app);
                    }
                }
                save_order(&d.apps, gone.as_deref());
            });
        }
        self.drag.press = None;
        unsafe {
            let _ = ReleaseCapture();
            // Com o mouse capturado a saída pode ter sido ignorada: rearma (avisa na hora se já saiu).
            let mut tme = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: self.hwnd,
                dwHoverTime: 0,
            };
            self.tracking = TrackMouseEvent(&mut tme).is_ok();
        }
        active
    }
}

/// Grava os fixados na ordem do dock: comentários e linhas de apps que não estão no dock
/// ficam como estão, os fixados vão para o fim e `gone` (desafixado) sai.
fn save_order(list: &[App], gone: Option<&str>) {
    let pinned: Vec<&str> =
        list[..end(list)].iter().filter(|a| a.pinned).map(|a| a.source.as_str()).collect();
    let cfg = apps::config_path();
    let text = std::fs::read_to_string(&cfg).unwrap_or_default();
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::new();
    for line in text.lines() {
        let l = line.trim();
        if !pinned.contains(&l) && gone != Some(l) {
            out.push_str(line);
            out.push_str(nl);
        }
    }
    for s in pinned {
        out.push_str(s);
        out.push_str(nl);
    }
    if let Some(dir) = cfg.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&cfg, out);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_dispara_uma_vez_depois_da_espera() {
        let t = Instant::now();
        let a = || Some("a".to_string());
        let mut s = None;
        assert!(!spring_step(&mut s, a(), t));
        assert!(!spring_step(&mut s, a(), t + SPRING / 2));
        assert!(spring_step(&mut s, a(), t + SPRING));
        assert!(!spring_step(&mut s, a(), t + SPRING * 2));
        // Outro ícone recomeça a espera; sair do dock zera.
        assert!(!spring_step(&mut s, Some("b".to_string()), t + SPRING * 2));
        assert!(spring_step(&mut s, Some("b".to_string()), t + SPRING * 3));
        assert!(!spring_step(&mut s, None, t + SPRING * 4));
        assert!(s.is_none());
    }
}
