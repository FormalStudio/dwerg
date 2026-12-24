use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use proto::{Event, HostCall, Node};
use rquickjs::{CatchResultExt, Context, Ctx, Function, Module, Persistent, Runtime};

use crate::{BUDGET, Instance, MEMORY, Output, cpu_time};

const PRELUDE: &str = include_str!("../../plugin-js/dwerg.js");

pub struct Engine;

impl Engine {
    pub fn new() -> Self {
        Engine
    }

    pub fn load(&mut self, path: &Path, settings: &str) -> Result<(Box<dyn Instance>, Output), String> {
        let source = std::fs::read(path).map_err(|error| error.to_string())?;
        let mut plugin = Plugin::new(settings)?;
        plugin.run(|ctx, prelude| {
            let (module, started) = Module::declare(ctx.clone(), "plugin", source)?.eval()?;
            started.result::<()>().transpose()?;
            prelude.view.clone().restore(ctx)?.call::<_, ()>((module.namespace()?,))
        })?;
        let output = plugin.output()?;
        Ok((Box::new(plugin), output))
    }
}

struct Prelude {
    view: Persistent<Function<'static>>,
    dispatch: Persistent<Function<'static>>,
    render: Persistent<Function<'static>>,
}

struct Plugin {
    // Declared before the runtime because persistent values have to be dropped first.
    prelude: Prelude,
    context: Context,
    _runtime: Runtime,
    calls: Rc<RefCell<Vec<(u32, HostCall)>>>,
    deadline: Rc<Cell<Duration>>,
}

impl Plugin {
    fn new(settings: &str) -> Result<Self, String> {
        let text = |error: rquickjs::Error| error.to_string();
        let runtime = Runtime::new().map_err(text)?;
        let deadline = Rc::new(Cell::new(cpu_time() + BUDGET));
        runtime.set_memory_limit(MEMORY);
        runtime.set_max_stack_size(256 * 1024);
        runtime.set_interrupt_handler(Some(Box::new({
            let deadline = deadline.clone();
            move || cpu_time() > deadline.get()
        })));
        let context = Context::full(&runtime).map_err(text)?;
        let calls = Rc::new(RefCell::new(Vec::new()));
        let prelude = context
            .with(|ctx| {
                let next = Cell::new(0);
                let sink = calls.clone();
                let call = Function::new(ctx.clone(), move |json: String| -> rquickjs::Result<u32> {
                    let call = serde_json::from_str(&json).map_err(|error| {
                        rquickjs::Error::new_from_js_message("object", "request", error.to_string())
                    })?;
                    next.set(next.get() + 1);
                    sink.borrow_mut().push((next.get(), call));
                    Ok(next.get())
                })?;
                ctx.globals().set("__call", call)?;
                let (module, _) = Module::declare(ctx.clone(), "dwerg", PRELUDE)?.eval()?;
                module.get::<_, Function>("__settings")?.call::<_, ()>((settings,))?;
                let export = |name| module.get(name).map(|function: Function| Persistent::save(&ctx, function));
                Ok(Prelude { view: export("__view")?, dispatch: export("__dispatch")?, render: export("__render")? })
            })
            .map_err(text)?;
        Ok(Plugin { prelude, context, _runtime: runtime, calls, deadline })
    }

    fn run<T>(&self, work: impl FnOnce(&Ctx, &Prelude) -> rquickjs::Result<T>) -> Result<T, String> {
        let result = self
            .context
            .with(|ctx| work(&ctx, &self.prelude).catch(&ctx).map_err(|error| error.to_string().trim().to_owned()));
        self.in_budget()?;
        result
    }

    fn in_budget(&self) -> Result<(), String> {
        let over = cpu_time() > self.deadline.get();
        if over { Err(format!("it used more than {} ms of processor time", BUDGET.as_millis())) } else { Ok(()) }
    }

    fn output(&mut self) -> Result<Output, String> {
        let drained = self.context.with(|ctx| ctx.drain_jobs().map_err(|error| error.to_string()));
        self.in_budget()?;
        drained?;
        let json: String = self.run(|ctx, prelude| prelude.render.clone().restore(ctx)?.call(()))?;
        let tree: Node = serde_json::from_str(&json).map_err(|error| format!("its interface is not valid: {error}"))?;
        Ok(Output { tree, calls: self.calls.take() })
    }
}

impl Instance for Plugin {
    fn handle(&mut self, event: &Event) -> Result<Output, String> {
        self.deadline.set(cpu_time() + BUDGET);
        let event = serde_json::to_string(event).map_err(|error| error.to_string())?;
        self.run(|ctx, prelude| prelude.dispatch.clone().restore(ctx)?.call::<_, ()>((event,)))?;
        self.output()
    }
}
