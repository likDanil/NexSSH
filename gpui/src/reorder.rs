use super::*;
use gpui::prelude::*;
use std::cell::Cell;
#[derive(Clone, PartialEq)]
pub enum Item {
    Group(String),
    Server(String, String),
}
struct Moving {
    source: Item,
    after: Cell<bool>,
    label: String,
}
struct Preview(String);
impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(rgb(0x394252))
            .text_color(rgb(0xffffff))
            .rounded_md()
            .py_1()
            .px_2()
            .text_sm()
            .child(self.0.clone())
    }
}
fn reorder<T>(items: &mut Vec<T>, from: usize, to: usize, after: bool) {
    if from == to {
        return;
    }
    let pos = to + usize::from(after) - usize::from(from < to);
    let moved = items.remove(from);
    items.insert(pos, moved)
}
impl Client {
    pub fn draggable(
        &self,
        node: Stateful<Div>,
        item: Item,
        label: &str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let valid = (!matches!(&item,Item::Group(g) if g.is_empty()))
            && (self.double || !matches!(item, Item::Server(..)));
        let target = item.clone();
        let source = item.clone();
        let marker = self.c("primary");
        node.when(valid, |r| {
            r.on_drag(
                Moving {
                    source,
                    after: Cell::new(false),
                    label: label.into(),
                },
                |drag, _, _, cx| cx.new(|_| Preview(drag.label.clone())),
            )
        })
        .on_drag_move::<Moving>(move |e, _, cx| {
            let pt = e.event.position;
            if e.bounds.contains(&pt) {
                let center = e.bounds.center();
                e.drag(cx).after.set(pt.y > center.y);
            }
        })
        .drag_over::<Moving>(move |s, d, _, _| {
            if d.source == target {
                return s;
            }
            match (&d.source, &target) {
                (Item::Server(..), Item::Group(_)) => s.bg(Rgba { a: 0.25, ..marker }),
                (Item::Group(_), Item::Group(g)) if g.is_empty() => s,
                (Item::Group(_), Item::Group(_)) | (Item::Server(..), Item::Server(..)) => {
                    if d.after.get() {
                        s.border_b_2()
                    } else {
                        s.border_t_2()
                    }
                    .border_color(marker)
                }
                _ => s,
            }
        })
        .on_drop(cx.listener(move |v, d: &Moving, _, cx| {
            let after = d.after.get();
            if d.source == item {
                return;
            }
            let result = match (&d.source, &item) {
                (Item::Group(src), Item::Group(dst)) => {
                    let mut groups = v.servers.groups.clone();
                    let (Some(a), Some(b)) = (
                        groups.iter().position(|x| x == src),
                        groups.iter().position(|x| x == dst),
                    ) else {
                        return;
                    };
                    reorder(&mut groups, a, b, after);
                    v.core.store.set_groups(groups)
                }
                (Item::Server(src, _), Item::Group(group)) => {
                    v.core.store.move_server(src, group, "", true)
                }
                (Item::Server(src, _), Item::Server(dst, group)) => {
                    v.core.store.move_server(src, group, dst, after)
                }
                _ => return,
            };
            if let Err(e) = result {
                v.notice = e.to_string()
            } else {
                v.servers = v.core.store.snapshot()
            }
            cx.notify()
        }))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn reorder_at_both_ends() {
        let mut v = vec![0, 1, 2, 3];
        reorder(&mut v, 0, 3, true);
        assert_eq!(v, [1, 2, 3, 0]);
        reorder(&mut v, 3, 0, false);
        assert_eq!(v, [0, 1, 2, 3]);
        reorder(&mut v, 1, 2, false);
        assert_eq!(v, [0, 1, 2, 3]);
    }
}
