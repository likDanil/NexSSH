//! Built-in modules and the composition point for approved Direct modules.
use super::*;

pub(crate) use nexssh_extensions::Slot;

trait Module: Sync {
    fn start(&self, _client: &mut Client, _window: &mut Window, _cx: &mut Context<Client>) {}
    fn compose(&self, slot: Slot, original: Div, client: &Client, cx: &mut Context<Client>) -> Div;
}

const MODULES: &[&dyn Module] = &[];

pub(crate) fn start(client: &mut Client, window: &mut Window, cx: &mut Context<Client>) {
    for module in MODULES {
        module.start(client, window, cx);
    }
}

pub(crate) fn compose(slot: Slot, mut view: Div, client: &Client, cx: &mut Context<Client>) -> Div {
    for module in MODULES {
        view = module.compose(slot, view, client, cx);
    }
    if !client.extension_bus.suspended {
        for hooks in client.direct_modules.values() {
            view = (hooks.compose)(slot, view, client, cx);
        }
    }
    client.compose_extensions(slot, view, cx)
}
