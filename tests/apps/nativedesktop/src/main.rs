//! A window with a text field, in NativeDesktop. It says what is in it.

use nd::prelude::*;

actions!(page, [Mark]);

struct Page {
    text: SharedString,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let field = text_field("field").text(self.text.clone()).w(px(400.));
        let field = field.on_change(cx.listener(|this, event: &TextChanged, _, cx| {
            this.text = event.text.clone();
            println!("text {}", this.text);
            cx.notify();
        }));
        let page = v_flex().id("page").size_full().p(px(20.)).context_menu(|menu, _, _| {
            menu.item("Mark", Mark).separator().item("Mark Again", Mark)
        });
        scaffold().toolbar(toolbar()).content(page.child(field))
    }
}

fn main() -> nd::Result<()> {
    Application::new(nd::manifest!()).run(|cx| {
        cx.open_window(WindowOptions::main("main").title("ready"), |_, cx| cx.new(|_| Page { text: "".into() }));
    })
}
