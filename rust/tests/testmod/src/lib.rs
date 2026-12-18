//! The runtime's test mod: Program.cs checks what it logs and what it leaves in Sample.

use std::cell::Cell;
use std::rc::Rc;

use toto::*;

toto::entry!(main);

fn check(what: &str, ok: bool) {
    if ok {
        log!("ok {what}");
    } else {
        error!("FAILED {what}");
    }
}

fn main() {
    log!("hello from {}", mod_name());
    let sample = class("Sample");

    // Objects, fields, properties, private members.
    let s: Obj = sample.new("Lace");
    check("constructor", s.get::<String>("Name") == "Lace");
    s.set("health", 9);
    check("set", s.get::<i32>("health") == 9);
    check("private field", s.get::<i32>("secret") == 42);
    check(
        "private method",
        s.call("Whisper", "HI").to::<String>() == "hi",
    );
    check(
        "class name",
        s.class_name() == "Sample" && s.is("Sample") && !s.is("String"),
    );
    check("display", s.to_string() == "Sample Lace");

    // Overloads, params arrays, out parameters, lists.
    check("overload int", s.call("Add", (2, 3)).to::<i64>() == 5);
    check(
        "overload float",
        s.call("Add", (2.0, 3.0)).to::<f64>() == 5.5,
    );
    check(
        "params",
        s.call("Join", ("a", "b", "c")).to::<String>() == "a-b-c",
    );
    let out: Vec<Value> = s.call("TryHalf", (10, Value::Null)).to();
    check(
        "out",
        out.len() == 2 && out[0] == Value::Bool(true) && out[1].clone().to::<i32>() == 5,
    );
    check(
        "array argument",
        sample.call("Sum", vec![1, 2, 3]).to::<i32>() == 6,
    );

    // Enums, by name or number.
    s.set("mood", "Angry");
    check(
        "enum by name",
        s.get::<String>("mood") == "Angry" && s.get::<i32>("mood") == 1,
    );
    s.set("mood", 0);
    check("enum by number", s.get::<String>("mood") == "Calm");

    // Collections.
    let numbers: Obj = s.get("Numbers");
    check("len", numbers.len() == 3);
    check("item", numbers.item(1).to::<i32>() == 2);
    numbers.call("Add", 4);
    let all: Vec<i32> = numbers.items().into_iter().map(|v| v.to()).collect();
    check("items", all == vec![1, 2, 3, 4]);
    let as_vec: Vec<i32> = s.get("Numbers");
    check("list as vec", as_vec.len() == 4);
    let table: Obj = s.get("Table");
    table.set_item("b", 2);
    check(
        "dictionary",
        table.item("a").to::<i32>() == 1 && table.item("b").to::<i32>() == 2,
    );

    // Vectors (the tests' stand-in for Unity's).
    s.set("Spot", vec3(1.0, 2.0, 3.0));
    check("vector", s.get::<Vec3>("Spot") == vec3(1.0, 2.0, 3.0));

    // Mistakes, as errors.
    let wrong = s.try_get::<i32>("Health");
    check(
        "did you mean",
        wrong
            .as_ref()
            .is_err_and(|e| e.message().contains("Did you mean “health”")),
    );
    check("wrong type", s.try_get::<i32>("Name").is_err());
    check("missing class", try_class("NoSuchClassAnywhere").is_none());
    check("null", sample.get::<Option<Obj>>("Nothing").is_none());

    // Statics.
    sample.set("Count", 3);
    check("static", sample.get::<i32>("Count") == 3);

    // Functions for C#: a delegate it calls, an event, and a call inside a call.
    sample.set("Doubler", func(|args| args[0].clone().to::<i32>() * 2));
    sample.listen("Ticked", |args| {
        class("Sample").set("Last", format!("ticked {}", args[0]));
    });
    let inner: i32 = sample
        .call(
            "Through",
            (func(|args| args[0].clone().to::<i32>() + 1), 41),
        )
        .to();
    check("call inside a call", inner == 42);

    // Hooks: double the damage, then add 100 to what's left.
    before("Sample.Hit", |hook| {
        let amount: i32 = hook.arg(0);
        hook.set_arg(0, amount * 2);
    });
    after("Sample.Hit", |hook| {
        let left: i32 = hook.result();
        hook.set_result(left + 100);
    });

    // Every frame, timers, tasks.
    let frames = Rc::new(Cell::new(0));
    let counted = frames.clone();
    on_update(move |_dt| {
        counted.set(counted.get() + 1);
        class("Sample").set("Frames", counted.get());
    });
    later(1.0, || log!("later ran"));
    start(async {
        log!("task started");
        wait(0.5).await;
        log!("task waited");
        next_frame().await;
        let started = frame();
        wait_until(move || frame() >= started + 3).await;
        log!("task done");
    });

    // Settings and files.
    check("setting", setting("Speed", 1.5, "How fast") == 1.5);
    check("write", write_text("out/test.txt", "hi there").is_ok());
    check(
        "read",
        read_text("out/test.txt").is_ok_and(|t| t == "hi there"),
    );
    check("read missing", read_text("nope.txt").is_err());
    let r = random();
    check("random", (0.0..1.0).contains(&r));

    // What crashes: Program.cs calls these one at a time.
    sample.set(
        "Boom",
        func(|args| {
            let n: i32 = args[0].clone().to();
            if n == 13 {
                panic!("unlucky {n}");
            }
            n
        }),
    );
    sample.set(
        "Nested",
        func(|_| {
            let boom: Obj = class("Sample").get("Boom");
            class("Sample").call("Through", (boom, 13)).to::<i32>()
        }),
    );
    sample.set(
        "Spin",
        func(|_| -> i32 {
            let mut n: u64 = 0;
            loop {
                n = n.wrapping_add(1);
                std::hint::black_box(n);
            }
        }),
    );
    sample.set("Misuse", func(|_| class("Sample").get::<i32>("Missing")));
    log!("main done");
}
