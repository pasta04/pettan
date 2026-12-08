//! Per-document undo history with coalescing (spec 01 §7).

use crate::error::{Error, Result};
use crate::model::{DocState, LayerId};
use std::time::{Duration, Instant};

/// Where a request came from (spec 05 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Origin {
    Ui,
    Mcp,
    Control,
    Open,
    Script,
    Internal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamKey {
    Adjust(&'static str),
    Angle,
    LayerTransform,
    Opacity,
}

/// Consecutive changes with the same key within 800 ms become one undo step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CoalesceKey {
    pub layer: LayerId,
    pub param: ParamKey,
}

pub const MAX_ENTRIES: usize = 200;
pub const COALESCE_WINDOW: Duration = Duration::from_millis(800);

#[derive(Debug, Clone)]
struct Entry {
    state: DocState,
    label: &'static str,
}

#[derive(Debug, Clone, Copy)]
struct Gesture {
    origin: Origin,
    /// Whether the state before the gesture has been pushed yet.
    pushed: bool,
}

#[derive(Debug, Clone, Default)]
pub struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    last_coalesce: Option<(CoalesceKey, Instant)>,
    gesture: Option<Gesture>,
}

impl History {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn begin_gesture(&mut self, origin: Origin) {
        self.gesture = Some(Gesture {
            origin,
            pushed: false,
        });
    }

    pub fn end_gesture(&mut self) {
        self.gesture = None;
        self.last_coalesce = None;
    }

    pub fn in_gesture(&self) -> bool {
        self.gesture.is_some()
    }

    fn push(&mut self, state: &DocState, label: &'static str) {
        self.undo.push(Entry {
            state: state.clone(),
            label,
        });
        if self.undo.len() > MAX_ENTRIES {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Records a change from `before` to `after`. Returns false when nothing changed.
    pub fn record(
        &mut self,
        before: &DocState,
        after: &DocState,
        label: &'static str,
        key: Option<CoalesceKey>,
        origin: Origin,
        now: Instant,
    ) -> bool {
        if before == after {
            return false;
        }
        if let Some(g) = self.gesture {
            if g.origin == origin {
                if !g.pushed {
                    self.push(before, label);
                    self.gesture = Some(Gesture { pushed: true, ..g });
                }
                return true;
            }
            // Another entry point edited the document: the gesture is over.
            self.end_gesture();
        }
        if let (Some(k), Some((lk, t))) = (key, self.last_coalesce) {
            if k == lk && now.saturating_duration_since(t) <= COALESCE_WINDOW && !self.undo.is_empty() {
                self.last_coalesce = Some((k, now));
                self.redo.clear();
                return true;
            }
        }
        self.push(before, label);
        self.last_coalesce = key.map(|k| (k, now));
        true
    }

    /// Returns the state to restore and its label.
    pub fn undo(&mut self, current: &DocState) -> Result<(DocState, &'static str)> {
        let e = self
            .undo
            .pop()
            .ok_or_else(|| Error::invalid("元に戻す操作がありません"))?;
        self.redo.push(Entry {
            state: current.clone(),
            label: e.label,
        });
        self.last_coalesce = None;
        self.gesture = None;
        Ok((e.state, e.label))
    }

    pub fn redo(&mut self, current: &DocState) -> Result<(DocState, &'static str)> {
        let e = self
            .redo
            .pop()
            .ok_or_else(|| Error::invalid("やり直す操作がありません"))?;
        self.undo.push(Entry {
            state: current.clone(),
            label: e.label,
        });
        self.last_coalesce = None;
        self.gesture = None;
        Ok((e.state, e.label))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{Image, PixelFormat};
    use std::sync::Arc;

    fn state(angle: f64) -> DocState {
        let img = Image::new(2, 2, PixelFormat::Gray8, vec![0; 4]).unwrap();
        let mut s = DocState::from_image(Arc::new(img), 1);
        s.frame.angle = angle;
        s
    }

    const K: CoalesceKey = CoalesceKey {
        layer: 1,
        param: ParamKey::Angle,
    };

    #[test]
    fn undo_redo() {
        let mut h = History::default();
        let t = Instant::now();
        assert!(h.record(&state(0.0), &state(1.0), "a", None, Origin::Ui, t));
        assert!(h.record(&state(1.0), &state(2.0), "b", None, Origin::Ui, t));
        let (s, l) = h.undo(&state(2.0)).unwrap();
        assert_eq!((s.frame.angle, l), (1.0, "b"));
        let (s, _) = h.redo(&s).unwrap();
        assert_eq!(s.frame.angle, 2.0);
        assert!(h.redo(&s).is_err());
    }

    #[test]
    fn no_change_is_not_recorded() {
        let mut h = History::default();
        // Pixels compare by Arc pointer, so the same state must be used on both sides.
        let s = state(0.0);
        assert!(!h.record(&s, &s.clone(), "a", None, Origin::Ui, Instant::now()));
        assert!(!h.can_undo());
    }

    #[test]
    fn coalesces_within_window() {
        let mut h = History::default();
        let t0 = Instant::now();
        h.record(&state(0.0), &state(0.1), "n", Some(K), Origin::Control, t0);
        h.record(
            &state(0.1),
            &state(0.2),
            "n",
            Some(K),
            Origin::Control,
            t0 + Duration::from_millis(500),
        );
        h.record(
            &state(0.2),
            &state(0.3),
            "n",
            Some(K),
            Origin::Control,
            t0 + Duration::from_millis(1200),
        );
        assert_eq!(h.undo.len(), 1, "window slides with each change");
        h.record(
            &state(0.3),
            &state(0.4),
            "n",
            Some(K),
            Origin::Control,
            t0 + Duration::from_millis(2100),
        );
        assert_eq!(h.undo.len(), 2);
        let other = CoalesceKey {
            layer: 1,
            param: ParamKey::Adjust("contrast"),
        };
        h.record(
            &state(0.4),
            &state(0.5),
            "c",
            Some(other),
            Origin::Control,
            t0 + Duration::from_millis(2200),
        );
        assert_eq!(h.undo.len(), 3);
        let (s, _) = h.undo(&state(0.5)).unwrap();
        assert_eq!(s.frame.angle, 0.4);
    }

    #[test]
    fn gesture_is_one_step_and_ends_on_other_origin() {
        let mut h = History::default();
        let t = Instant::now();
        h.begin_gesture(Origin::Ui);
        h.record(&state(0.0), &state(1.0), "drag", None, Origin::Ui, t);
        h.record(
            &state(1.0),
            &state(2.0),
            "drag",
            None,
            Origin::Ui,
            t + Duration::from_secs(5),
        );
        assert_eq!(h.undo.len(), 1);
        h.record(&state(2.0), &state(3.0), "mcp", None, Origin::Mcp, t);
        assert!(!h.in_gesture());
        assert_eq!(h.undo.len(), 2);
    }

    #[test]
    fn caps_entries() {
        let mut h = History::default();
        let t = Instant::now();
        for i in 0..(MAX_ENTRIES + 10) {
            h.record(&state(i as f64), &state(i as f64 + 1.0), "x", None, Origin::Ui, t);
        }
        assert_eq!(h.undo.len(), MAX_ENTRIES);
        assert_eq!(h.undo[0].state.frame.angle, 10.0);
    }
}
