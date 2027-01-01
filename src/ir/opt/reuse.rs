use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Key {
    Binary(Bin, Ty),
    Unary(Un, Ty),
    Cast(Ty, Ty),
    Guard(Bin, Ty),
    Memory(Ty),
}

struct Entry {
    key: Key,
    a: Src,
    b: Src,
    value: Src,
    store: Option<usize>,
}

// Never infer non-aliasing from unequal base registers or storage offsets.
// Two intervals relative to the same base suffice for constant subscripts.
fn separate(ty: Ty, i: Src, other: Ty, j: Src) -> bool {
    let range = |t, k| {
        if let K(k) = k {
            let start = size(t).checked_mul(k)?;
            Some((start, start.checked_add(size(t))?))
        } else {
            None
        }
    };
    matches!((range(ty,i),range(other,j)),(Some((lo,hi)),Some((a,b))) if hi<=a || b<=lo)
}

#[derive(Default)]
pub(super) struct Cache(Vec<Entry>);
impl Cache {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn apply(&mut self, op: &mut Op, i: usize, keep: &mut [bool]) {
        use Key::*;
        if matches!(op, Op::Host { .. } | Op::Call { .. }) {
            self.clear();
            return;
        }
        let item = match *op {
            Op::Bin { op, ty, d, a, b } => Some((Binary(op, ty), a, b, R(d))),
            Op::Un { op, ty, d, a } => Some((Unary(op, ty), a, K(0), R(d))),
            Op::Cast { from, to, d, a } => Some((Cast(from, to), a, K(0), R(d))),
            Op::Guard { op, ty, a, b, .. } => Some((Guard(op, ty), a, b, K(0))),
            Op::Load { ty, d, base, i } => Some((Memory(ty), base, i, R(d))),
            Op::Store { ty, base, i, v } => Some((Memory(ty), base, i, v)),
            _ => None,
        };
        let store = matches!(op, Op::Store { .. }).then_some(i);
        if let Some((key, a, b, value)) = item
            && let Some(old) = self
                .0
                .iter()
                .rev()
                .find(|e| e.key == key && e.a == a && e.b == b)
        {
            if store.is_some() {
                if let Some(k) = old.store {
                    keep[k] = false;
                }
            } else if let R(d) = value {
                *op = Op::Set { d, s: old.value };
                if old.value == value {
                    keep[i] = false;
                    return;
                }
            } else {
                keep[i] = false;
                return;
            }
        }
        if matches!(op, Op::Guard { .. } | Op::Branch { .. }) {
            for e in &mut self.0 {
                e.store = None;
            }
        }
        if let Op::Load { ty, base, i, .. } = *op {
            for e in &mut self.0 {
                if let Memory(t) = e.key
                    && (base != e.a || !separate(ty, i, t, e.b))
                {
                    e.store = None;
                }
            }
        }
        if let Op::Store { ty, base, i, .. } = *op {
            self.0.retain(|e| match e.key {
                Memory(t) => base == e.a && separate(ty, i, t, e.b),
                _ => true,
            });
        }
        if let [r] = outputs(op) {
            let r = R(*r);
            self.0.retain(|e| e.a != r && e.b != r && e.value != r);
            if let Some((_, a, b, _)) = item
                && (a == r || b == r)
            {
                return;
            }
        }
        if let Some((key, a, b, value)) = item
            && !matches!(op, Op::Set { .. })
        {
            if self.0.len() == 80 {
                self.0.remove(0);
            }
            self.0.push(Entry {
                key,
                a,
                b,
                value,
                store,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reuse_across_independent_updates() {
        let mut c = Cache::default();
        let mut keep = [true; 65];
        for i in 0..64 {
            let mut store = Op::Store {
                base: R(0),
                ty: U64,
                i: K(i),
                v: K(i + 1),
            };
            c.apply(&mut store, i as usize, &mut keep);
        }
        let mut load = Op::Load {
            base: R(0),
            ty: U64,
            i: K(0),
            d: 1,
        };
        c.apply(&mut load, 64, &mut keep);
        assert!(matches!(load, Op::Set { s: K(1), .. }));
    }

    #[test]
    fn overlapping_store_and_observed_store() {
        let store = |base, ty, i| Op::Store {
            base,
            ty,
            i: K(i),
            v: K(4),
        };
        let load = Op::Load {
            ty: U64,
            d: 2,
            base: R(0),
            i: K(0),
        };
        let mut ops = [
            store(R(0), U64, 0),
            store(R(0), Ty::U(8), 8),
            load.clone(),
            store(R(0), Ty::U(8), 7),
            load.clone(),
            store(R(1), U64, 9),
            load,
            store(R(0), U64, 0),
            Op::Guard {
                op: Bin::Lt,
                ty: U64,
                a: R(1),
                b: K(5),
                trap: 0,
            },
            store(R(0), U64, 0),
            store(R(0), U64, 0),
        ];
        let mut c = Cache::default();
        let mut keep = [true; 11];
        for (i, op) in ops.iter_mut().enumerate() {
            c.apply(op, i, &mut keep);
        }
        assert!(matches!(ops[2], Op::Set { s: K(4), .. }));
        assert!(matches!(ops[4], Op::Load { .. }));
        assert!(matches!(ops[6], Op::Load { .. }));
        assert!(keep[7] && !keep[9] && keep[10]);
    }
}
