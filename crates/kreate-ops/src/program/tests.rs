use super::*;

/// A scene of a few names, which writes down what it was asked to do.
#[derive(Default)]
struct Scene {
    lines: Vec<(usize, String)>,
    said: Vec<String>,
    /// How many objects the lines made.
    made: usize,
    /// The line, counted from one, that fails.
    fails: usize,
}

impl Host for Scene {
    fn line(&mut self, at: usize, line: &str) -> Result<Value, Stop> {
        self.lines.push((at, line.to_string()));
        if self.lines.len() == self.fails {
            return Err(Stop);
        }
        Ok(match line.contains(".add_") {
            true => {
                self.made += 1;
                Value::Text(format!("Cube.{:03}", self.made))
            }
            false => Value::None,
        })
    }

    fn ask(&mut self, what: &str, args: &[Value]) -> Result<Value, String> {
        let of = args.first().and_then(Value::text).unwrap_or("Base");
        match (what, of) {
            ("size", "Base") => Ok(Value::Vector(vec![0.2, 0.3, 0.05])),
            ("bbox", "Base") => Ok(Value::Vector(vec![-0.1, -0.15, 0.0, 0.1, 0.15, 0.05])),
            // Where what the lines have made so far has got to.
            ("pos", _) => Ok(Value::Vector(vec![self.made as f64, 0.0, 0.0])),
            ("param", "width") => Ok(Value::Number(0.04)),
            ("material", _) => Ok(Value::Uid(281_474_976_710_657)),
            ("exists", name) => Ok(Value::Bool(name == "Base")),
            ("objects", _) => Ok(Value::list(vec!["Base".into(), "Leg".into()])),
            _ => Err(format!("{what}({of:?}) matched nothing in the scene")),
        }
    }

    fn say(&mut self, _: usize, text: &str) {
        self.said.push(text.to_string());
    }
}

fn run(source: &str) -> (Scene, Result<(), Stopped>) {
    let mut scene = Scene::default();
    let program = Program::parse(source).unwrap_or_else(|m| panic!("{m}\n{source}"));
    let done = program.run(&mut scene);
    (scene, done)
}

/// What the lines of a script come to, for one that has nothing wrong in it.
fn lines(source: &str) -> Vec<String> {
    let (scene, done) = run(source);
    done.unwrap_or_else(|s| panic!("{s:?}\n{source}"));
    scene.lines.into_iter().map(|(_, line)| line).collect()
}

/// What stops a script.
fn wrong(source: &str) -> String {
    match Program::parse(source) {
        Err(mistake) => mistake.to_string(),
        Ok(program) => match program.run(&mut Scene::default()) {
            Err(Stopped {
                mistake: Some(mistake),
                ..
            }) => mistake.to_string(),
            other => panic!("nothing wrong, but {other:?}\n{source}"),
        },
    }
}

/// The one value of `kreate.ops.a(v=…)` after the lines before it.
fn worked_out(before: &str, value: &str) -> String {
    let lines = lines(&format!("{before}\nkreate.ops.a(v={value})"));
    lines[0]
        .strip_prefix("kreate.ops.a(v=")
        .and_then(|l| l.strip_suffix(')'))
        .unwrap()
        .to_string()
}

fn near(before: &str, value: &str, wanted: f64) {
    let got: f64 = worked_out(before, value).parse().unwrap();
    assert!((got - wanted).abs() < 1e-12, "{value}: {got} not {wanted}");
}

/// Each line is `expression => what Python prints for it`.
fn prints(before: &str, cases: &str) {
    for case in cases.lines().filter(|l| !l.trim().is_empty()) {
        let (e, wanted) = case.split_once(" => ").expect(case);
        let (scene, done) = run(&format!("{before}\nprint({})", e.trim()));
        done.unwrap_or_else(|s| panic!("{case}: {s:?}"));
        assert_eq!(scene.said, vec![wanted.trim().to_string()], "{case}");
    }
}

#[test]
fn plain_lines_pass_through() {
    let s = "kreate.ops.object.add_primitive(shape=\"cube\", size=20mm, location=(0, 0, 1))";
    assert_eq!(lines(s), vec![s.to_string()]);
}

#[test]
fn names_loops_and_arithmetic_unroll_into_lines() {
    let s = "d = 6mm\n\
             pitch = 2 * 10mm\n\
             for i in range(3):\n\
             \x20   kreate.ops.object.add_primitive(shape=\"cylinder\", size=d, location=(i * pitch, 0, 0))";
    let lines = lines(s);
    assert_eq!(lines.len(), 3);
    assert_eq!(
        lines[2],
        "kreate.ops.object.add_primitive(shape=\"cylinder\", size=0.006, location=(0.04, 0, 0))"
    );
}

#[test]
fn a_bolt_circle_and_nested_loops() {
    let s = "r = 30mm\n\
             for k in range(4):\n\
             \x20   a = k * 90deg\n\
             \x20   kreate.ops.object.add_primitive(location=(r * cos(a), r * sin(a), 0))";
    let circle = lines(s);
    assert_eq!(circle.len(), 4);
    assert!(circle[1].contains("0.03"), "{}", circle[1]);
    let grid = "for x in [0, 1]:\n    for y in range(1, 4, 2):\n        kreate.ops.object.add_primitive(location=(x, y, 0))";
    let grid = lines(grid);
    assert_eq!(grid.len(), 4);
    assert_eq!(
        grid[3],
        "kreate.ops.object.add_primitive(location=(1.0, 3.0, 0))"
    );
}

#[test]
fn literals_and_last_are_left_for_the_runner() {
    let s = "n = 2\nkreate.ops.object.set_transform(object=\"$last\", scale=(n, n, 1), location=(5mm, 0, -2cm))";
    assert_eq!(
        lines(s)[0],
        "kreate.ops.object.set_transform(object=\"$last\", scale=(2.0, 2.0, 1), location=(5mm, 0, -2cm))"
    );
    // Without its quotes too, and in the other kind.
    assert_eq!(
        lines("kreate.ops.a(object=$last, b='it''s', on=true)")[0],
        "kreate.ops.a(object=\"$last\", b=\"its\", on=True)"
    );
}

#[test]
fn indexes_and_queries_work_inside_arithmetic() {
    let b = "b = (1, 2, 3)\nd = (10, 20, 30)";
    near(b, "b[2] + d[2]", 33.0);
    near(b, "-b[0]", -1.0);
    near(b, "10mm + b[0]", 1.01);
    near(b, "(b[0] + b[1]) * max(b[2], d[0])", 30.0);
    near(b, "d[b[0]]", 20.0);
    near("", "size(\"Base\")[2] / 2", 0.025);
    near("", "size('Base').y", 0.3);
    near("", "param(\"width\") * 2 + size(\"Base\")[0]", 0.28);
    near(b, "len(b) * 2", 6.0);
    // A sum that ends in an index, named and then used in a tuple.
    assert_eq!(
        worked_out(&format!("{b}\nz = b[2] + d[2]"), "(0, z, b[0] - 1)"),
        "(0, 33.0, 0.0)"
    );
    // A name that is also a query's is still a name, and the query still one.
    near("size = 5mm", "size * 2", 0.01);
    near("size = size(\"Base\")", "size.x + size(\"Base\").x", 0.4);
    near("", "size (\"Base\")[1] * 2", 0.6);
}

/// The whole of a script is not worked out first: what a line changed, the
/// next one sees.
#[test]
fn the_scene_is_asked_when_the_line_is_reached() {
    let s = "\
for i in range(3):
    kreate.ops.object.add_primitive(shape='cube', location=pos('Base'))";
    let lines = lines(s);
    for (i, line) in lines.iter().enumerate() {
        assert!(line.contains(&format!("({i}.0, 0.0, 0.0)")), "{line}");
    }
}

#[test]
fn a_call_is_worth_the_name_of_what_it_made() {
    let s = "\
legs = [kreate.ops.object.add_primitive(shape='cube') for i in range(2)]
top = kreate.ops.object.add_primitive(shape='cube')
for leg in legs:
    kreate.ops.object.set_parent(object=leg, parent=top)";
    assert_eq!(
        lines(s)[3..],
        [
            "kreate.ops.object.set_parent(object=\"Cube.001\", parent=\"Cube.003\")",
            "kreate.ops.object.set_parent(object=\"Cube.002\", parent=\"Cube.003\")",
        ]
    );
}

#[test]
fn texts_put_together_and_escaped() {
    let i = "i = 0\nname = \"Bolt\"";
    assert_eq!(worked_out(i, "f\"A_{i}\" + \"_x\""), "\"A_0_x\"");
    assert_eq!(worked_out(i, "str(i) + str(i)"), "\"00\"");
    assert_eq!(worked_out(i, "name + \"_\" + str(i)"), "\"Bolt_0\"");
    assert_eq!(worked_out(i, "\"a+b\""), "\"a+b\"");
    assert_eq!(
        worked_out("", "f\"{size(\"Base\")[2]} thick\""),
        "\"0.05 thick\""
    );
    // A backslash named and written out again is the same backslash.
    assert_eq!(
        worked_out("p = \"C:\\\\a\"", "p"),
        "\"C:\\\\a\"",
        "not doubled"
    );
    assert_eq!(
        worked_out("p = \"say \\\"hi\\\"\"", "p"),
        "\"say \\\"hi\\\"\""
    );
    assert_eq!(worked_out("", "r'C:\\new'"), "\"C:\\\\new\"");
    assert_eq!(worked_out("", "'''two\nlines'''"), "\"two\\nlines\"");
    prints(
        "i = 7\nx = 1234.5678\nname = 'Leg'",
        "f'{i:03d}' => 007
         f'{x:.2f}' => 1234.57
         f'{x:,.1f}' => 1,234.6
         f'|{x:10.1f}|' => |    1234.6|
         f'|{name:>5}|{name:<5}|{name:^5}|' => |  Leg|Leg  | Leg |
         f'{0.256:.0%}' => 26%
         f'{{{i}}}' => {7}
         f'{name!r}' => Leg
         '%s_%02d' % (name, i) => Leg_07
         '%.1f%%' % 12.34 => 12.3%
         '{}_{:02d}'.format(name, i) => Leg_07
         '{0}{0}{n}'.format(name, n=1) => LegLeg1
         name.upper() + name.lower() => LEGleg
         'a, b,c'.split(',') => [\"a\", \" b\", \"c\"]
         '-'.join(['a', 'b']) => a-b
         ' x '.strip() + str(name.startswith('L')) => xTrue
         str(i).zfill(3) => 007
         'Table.001'.split('.')[0] => Table
         name[0] + name[-1] + name[::-1] => LggeL
         'ab' * 2 => abab",
    );
}

#[test]
fn a_comment_after_a_line_is_left_out() {
    let s = "for i in range(2):  # two of them\n    kreate.ops.a(name=\"Bolt #1\", v=i) # here";
    assert_eq!(
        lines(s),
        vec![
            "kreate.ops.a(name=\"Bolt #1\", v=0.0)",
            "kreate.ops.a(name=\"Bolt #1\", v=1.0)"
        ]
    );
}

#[test]
fn conditionals_fstrings_tuple_indexing_and_scene_queries_work() {
    let script = "\
dims = size(\"Base\")
top_z = bbox(\"Base\")[5]
for i in range(4):
    if i == 0:
        kreate.ops.object.add_primitive(name=f\"Corner_{i}\", location=(0, 0, top_z))
    elif i % 2 == 1 and dims[0] >= 0.1:
        kreate.ops.object.add_primitive(name=\"Odd_\" + str(i), location=(dims[0], 0, top_z))
    else:
        kreate.ops.object.add_primitive(name=f\"Even_{i}\", location=(0, dims[1], top_z))";
    assert_eq!(
        lines(script),
        [
            "kreate.ops.object.add_primitive(name=\"Corner_0\", location=(0, 0, 0.05))",
            "kreate.ops.object.add_primitive(name=\"Odd_1\", location=(0.2, 0, 0.05))",
            "kreate.ops.object.add_primitive(name=\"Even_2\", location=(0, 0.3, 0.05))",
            "kreate.ops.object.add_primitive(name=\"Odd_3\", location=(0.2, 0, 0.05))",
        ]
    );
}

/// The way a script is written by somebody who writes Python.
#[test]
fn what_python_has_works_as_it_does_there() {
    let s = "\
import math
from random import uniform

COUNT = 3
made = []

def leg(x, y, height=0.7, *, name=None):
    pass
";
    assert!(wrong(s).contains("no `*`"), "a bare star is told");
    let s = "\
import math

COUNT, radius = 3, 0.5
made = []
total = 0

def leg(
    x: float,
    y: float = 0,
    height=70cm,
) -> str:
    \"\"\"One leg, standing on the floor.\"\"\"
    global total
    total += 1
    name = kreate.ops.object.add_primitive(
        shape='cylinder',
        location=(x, y, height / 2),  # its middle
        name=None,
    )
    made.append(name)
    return name

for i in range(COUNT):
    angle = 2 * math.pi * i / COUNT
    leg(radius * math.cos(angle), y=radius * math.sin(angle))
kreate.ops.object.a(n=len(made), t=total, last=made[-1])
";
    let lines = lines(s);
    assert_eq!(lines.len(), 4);
    assert_eq!(
        lines[0], "kreate.ops.object.add_primitive(shape=\"cylinder\", location=(0.5, 0.0, 0.35))",
        "what is None is left out"
    );
    assert_eq!(
        lines[3],
        "kreate.ops.object.a(n=3.0, t=3.0, last=\"Cube.003\")"
    );
    prints(
        "xs = [3, 1, 2]\nd = {'a': 1, 'b': 2}\nt = (1, 2)\nv = vec(1, 2, 3)",
        "7 // 2, -7 // 2, -7 % 3, 2 ** -1 => 3 -4 2 0.5
         -2 ** 2 => -4
         1 < 2 < 3, 1 < 2 > 5, not 1 == 2 => True False True
         0 or 'x', 1 and 0, None or 5 => x 0 5
         1 if xs else 2 => 1
         sorted(xs), sorted(xs, reverse=True), xs => [1, 2, 3] [3, 2, 1] [3, 1, 2]
         min(xs), max(3, 9), sum(xs), len(d) => 1 9 6 2
         [x * 2 for x in xs if x > 1] => [6, 4]
         [(i, x) for i, x in enumerate(xs)] => [(0, 3), (1, 1), (2, 2)]
         {k: v2 * 10 for k, v2 in d.items()} => {\"a\": 10, \"b\": 20}
         [a + b for a in 'xy' for b in '12'] => [\"x1\", \"x2\", \"y1\", \"y2\"]
         list(zip(xs, 'abc')) => [(3, \"a\"), (1, \"b\"), (2, \"c\")]
         2 in xs, 5 not in xs, 'a' in d, 'b' in 'abc' => True True True True
         d['a'], d.get('z', 0), list(d), d.values() => 1 0 [\"a\", \"b\"] [1, 2]
         xs[-1], xs[1:], xs[:-1], xs[::2], xs[::-1] => 2 [1, 2] [3, 1] [3, 2] [2, 1, 3]
         t + (3,), [1] + [2], [0] * 3 => (1, 2, 3) [1, 2] [0, 0, 0]
         v + (1, 1, 1), v * 2, 2 * v, v / 2, -v, v - v => (2, 3, 4) (2, 4, 6) (2, 4, 6) (0.5, 1, 1.5) (-1, -2, -3) (0, 0, 0)
         v.x + v.z, v[1], (v + v).y => 4 2 4
         round(2.5), round(3.14159, 2), int(3.9), int('12'), abs(-2) => 2 3.14 3 12 2
         any([0, 1]), all([0, 1]), all([]) => True False True
         math.hypot(3, 4), math.floor(-0.5), math.degrees(math.pi) => 5 -1 180
         dist((0, 0, 0), (0, 3, 4)), lerp(0, 10, 0.25), clamp(5, 0, 1) => 5 2.5 1
         1 == 1.0, (1, 2) == t, xs == [3, 1, 2], 'a' == 1 => True True True False
         [*xs, *[9]] => [3, 1, 2, 9]"
            .lines()
            .take(24)
            .collect::<Vec<_>>()
            .join("\n")
            .as_str(),
    );
}

/// Every name of a list is the same list, as in Python.
#[test]
fn lists_are_shared_and_not_copied() {
    let s = "\
a = [1]
b = a
b.append(2)
def add(to, x):
    to.append(x)
add(a, 3)
rows = []
for i in range(2):
    row = []
    rows.append(row)
    for j in range(2):
        row.append(i * j)
rows[0][1] = 7
b += [4]
c = a.copy()
c.clear()
d = {}
for x in 'aba':
    d[x] = d.get(x, 0) + 1
d['a'] *= 10
a.insert(0, 0)
gone = a.pop()
a.remove(2)
print(a, b, rows, c, d, gone)";
    let (scene, done) = run(s);
    done.unwrap();
    assert_eq!(
        scene.said,
        ["[0, 1, 3] [0, 1, 3] [[0, 7], [0, 1]] [] {\"a\": 20, \"b\": 1} 4"]
    );
}

#[test]
fn loops_stop_when_they_are_told() {
    let s = "\
n = 0
while True:
    n += 1
    if n % 2: continue
    if n > 6: break
    kreate.ops.a(v=n)
def first(xs):
    for x in xs:
        if x > 2:
            return x
    return None
kreate.ops.b(v=first([1, 2, 3, 4]), w=first([]))";
    assert_eq!(
        lines(s),
        [
            "kreate.ops.a(v=2.0)",
            "kreate.ops.a(v=4.0)",
            "kreate.ops.a(v=6.0)",
            "kreate.ops.b(v=3.0)",
        ]
    );
}

#[test]
fn points_uids_and_dicts_reach_the_operator() {
    let s = "\
pts = [(0, 0), (1, 0.5)]
more = {'segments': 8, 'closed': True}
kreate.ops.a(points=pts, uid=material('Oak'), at=pos('Base') + (0, 0, 1), **more)
kreate.ops.a(points=[(x, x * x) for x in range(2)], size=[1, 2mm])";
    assert_eq!(
        lines(s),
        [
            "kreate.ops.a(points=[(0.0, 0.0), (1.0, 0.5)], uid=281474976710657, at=(0.0, 0.0, 1.0), segments=8.0, closed=True)",
            "kreate.ops.a(points=[(0.0, 0.0), (1.0, 1.0)], size=[1, 2mm])",
        ]
    );
}

/// The same numbers in every run, or what was tried is not what is applied.
#[test]
fn chance_is_the_same_every_time() {
    let s = "\
import random
random.seed(3)
xs = [random.uniform(-1, 1) for i in range(100)]
ys = [random.randint(1, 3) for i in range(100)]
order = list(range(5))
random.shuffle(order)
print(min(xs) >= -1, max(xs) < 1, sorted(set(ys)), sorted(order), random.choice([4]))
print(xs[0], order)";
    let (first, second) = (run(s).0.said, run(s).0.said);
    assert_eq!(first, second);
    assert_eq!(first[0], "True True [1, 2, 3] [0, 1, 2, 3, 4] 4");
}

#[test]
fn mistakes_say_their_line() {
    let says = |source: &str, part: &str| {
        let why = wrong(source);
        assert!(why.contains(part), "{source}\nsays {why}\nand not {part}");
    };
    says("for i in range(3)\n    x", "colon");
    says("x = 1 +", "line 1, `x = 1 +`");
    says("for i in range(1000000):\n    kreate.ops.a()", "100000");
    says("for i in range(2):\nkreate.ops.a()", "no indented");
    says(
        "a = 1\nb = a / 0",
        "line 2, `b = a / 0`: a division by zero",
    );
    says("kreate.ops.a(v=(1, 2)", "opened here is never closed");
    says("t = 'abc", "never closed");
    says("t = (1, 2)\nu = t * 2", "vec(1, 2)");
    says("x = 5kg", "no unit called kg");
    says("xs = [1]\ny = xs[3]", "there are 1");
    says("def f(a):\n    return a\nf()", "f needs `a`");
    says(
        "n = 0\ndef f():\n    n += 1\nf()",
        "line 3, `n += 1`: `n` is from outside",
    );
    says("kreate.ops.a(5)", "name=value");
    says("import bpy", "not Blender");
    says("f = lambda x: x", "use a def");
    says("break", "outside a loop");
    says("if True:\n    a = 1\n  b = 2", "no line above");
    says("y = x\nx = 1", "`x` has no value yet");
    says("a, b = 1, 2, 3", "3 values for 2 names");
    says("x = sorted([1, 'a'])", "cannot be sorted");
    says("x = 'a' < 1", "cannot be compared");
}

#[test]
fn the_rest_of_a_stopped_script_is_told() {
    let s = "\
a = 1
kreate.ops.a(v=a)
kreate.ops.b()

for i in range(3):  # all of it
    kreate.ops.c()
kreate.ops.d()";
    let mut scene = Scene {
        fails: 2,
        ..Scene::default()
    };
    let stopped = Program::parse(s).unwrap().run(&mut scene).unwrap_err();
    assert_eq!(stopped.mistake, None, "the host has told it");
    assert_eq!(
        scene.lines.iter().map(|(at, _)| *at).collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!(
        stopped.left,
        [
            (5, "for i in range(3):".to_string()),
            (7, "kreate.ops.d()".to_string())
        ]
    );
}

/// What a script takes has an end, however it is written — in time, in memory
/// and on a stack as small as Windows gives a main thread.
#[test]
fn a_script_cannot_take_the_application_with_it() {
    fn small_stack(run: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new()
            .stack_size(700 * 1024)
            .spawn(run)
            .unwrap()
            .join()
            .expect("no overflow");
    }
    let says = |source: String, part: &'static str| {
        small_stack(move || {
            let why = wrong(&source);
            let head: String = source.chars().take(80).collect();
            assert!(why.contains(part), "{head}\nsays {why}\nand not {part}");
        });
    };
    let nested =
        |open: &str, close: &str| format!("x = {}1{}", open.repeat(9000), close.repeat(9000));
    says(
        "for i in range(5000):\n  for j in range(5000):\n    for k in range(5000):\n      x = 1"
            .into(),
        "steps",
    );
    says("while True: pass".into(), "steps");
    says(nested("(", ")"), "deep");
    says(nested("[", "]"), "deep");
    says(nested("-", ""), "deep");
    says(nested("not ", ""), "deep");
    says(nested("abs(", ")"), "deep");
    says(nested("x if x else ", ""), "deep");
    says(nested("2**", ""), "deep");
    let steps = |n: usize| -> String {
        (0..n)
            .map(|i| format!("{}if 1:\n", " ".repeat(i)))
            .collect()
    };
    says(steps(3000), "deep");
    let set_in: String = (0..3000)
        .map(|i| format!("{}x = 1\n", " ".repeat(i)))
        .collect();
    says(set_in, "deep");
    says(
        "def f(n):\n    return f(n + 1)\nf(0)".into(),
        "calls itself",
    );
    says(
        "def f(n):\n    for i in [1]:\n        if n: return [f(n + 1)][0]\nf(1)".into(),
        "calls itself",
    );
    says("a = 'x'\nfor i in range(100): a += a".into(), "too long");
    says("a = [1]\nfor i in range(100): a = a + a".into(), "too long");
    says("a = 'x' * 1000000000".into(), "too long");
    says("a = (1,)\nwhile True: a = (a,)".into(), "too long");
    // Told before it is made: each of these is larger than any memory, or
    // doubles until it is.
    let t = "t = 'x' * 1000000\nxs = list(range(1000))\n";
    for far_too_much in [
        "[t] * 100000",
        "t.join([''] * 100000)",
        "t.replace('x', t)",
        "('{0}' * 100000).format(t)",
        "('%1000s' * 100000) % tuple([1] * 100000)",
        "sum([xs] * 100000, [])",
        "sum(['x' * 500] * 10000 * 9, '')",
        "list(zip(*[xs] * 100000))",
        "max(*[*xs, *xs] * 1000, *[t] * 1000)",
        "list(t * 9)",
        "(t * 9).split('x')",
        "str([t] * 1000) + str([t] * 1000)",
    ] {
        says(format!("{t}a = {far_too_much}"), "too long");
    }
    for doubles in [
        "xs.extend(xs)",
        "xs += xs",
        "xs = [*xs, *xs]",
        "xs = xs + xs",
        "t = f'{t}{t}'",
        "t = '%s%s' % (t, t)",
        "t = t.replace('x', 'xx')",
        "a = b = c = t",
        "print(t)",
        "kreate.ops.a(v=t)",
        "xs.append(('y' * 9000, [t]))",
    ] {
        let source = format!("{t}for i in range(1000): {doubles}");
        says(source, "too long");
    }
    // Written out in the script, and so never made: kept all the same.
    let long = "y".repeat(10_000);
    says(
        format!("xs = [0] * 100000\nfor i in range(100000): xs[i] = '{long}'"),
        "too long",
    );
    says(
        format!(
            "xs = []\ndef f(i, t='{long}'):\n    xs.append((i, t))\nfor i in range(100000): f(i)"
        ),
        "too long",
    );
    says(
        "for i in range(5001): kreate.ops.a()".into(),
        "more than 5000 lines",
    );
    says(
        "for i in range(100):\n  for j in range(100): kreate.ops.a()".into(),
        "more than 5000 lines",
    );
    // Lists without end: held, written, compared and let go of.
    small_stack(|| {
        prints(
            "a = []\na.append(a)\nb = []\nfor i in range(60000): b = [b]",
            "a => [...]
             b => [...]
             a == b, a in [1] => False False
             a == a, a in [1, a], [a].index(a) => True True 0",
        );
        let deep =
            "c = []\nroot = c\nfor i in range(60000):\n    d = []\n    c.append((d,))\n    c = d";
        run(deep).1.unwrap();
    });
    // The deepest that is let through runs on it too.
    small_stack(|| {
        let brackets = |n: usize| format!("x = {}1{}", "(".repeat(n), ")".repeat(n));
        let deepest = (1..200)
            .take_while(|n| Program::parse(&brackets(*n)).is_ok())
            .last();
        assert!(deepest >= Some(20), "{deepest:?}");
        let s = "\
def tree(n):
    if n > 0:
        for side in [-1, 1]:
            kreate.ops.a(v=n)
            tree(n - 1)
tree(7)";
        assert_eq!(lines(s).len(), 254);
    });
}

/// One step can go through as much as a script may make, and is stopped too.
#[test]
fn no_step_takes_longer_than_there_is_time() {
    use super::value::{first, Room};
    use std::time::{Duration, Instant};
    let long_ago = Instant::now().checked_sub(Duration::from_secs(60));
    let long_ago = long_ago.expect("the machine has been on for a minute");
    let (over, going) = (Room::new(9999, long_ago), Room::new(9999, Instant::now()));
    let xs: Vec<Value> = (0..100).map(|i| Value::Number(f64::from(i))).collect();
    let (list, wanted) = (Value::list(xs.clone()), Value::Number(99.0));
    assert_eq!(first(&xs, &wanted, going), Ok(Some(99)));
    assert!(first(&xs, &wanted, over).is_err());
    let call = |name: &str, room| builtins::call(name, vec![list.clone()], Vec::new(), room);
    for name in ["set", "max", "min"] {
        assert!(call(name, going).is_ok(), "{name}");
        let why = call(name, over).unwrap_err();
        assert!(why.contains("worked out for 20 seconds"), "{name}: {why}");
    }
    let count = |room| builtins::method(&list, "count", vec![wanted.clone()], &[], room);
    assert_eq!(count(going), Ok(Value::Number(1.0)));
    assert!(count(over).is_err());
}

/// What is taken from a list is copied, and nothing else of it: the answers
/// are those Python has.
#[test]
fn parts_of_lists_and_texts_are_what_they_are_in_python() {
    prints(
        "xs = [1, 2, 3, 4]\nd = {'a': 1, 'b': [2]}\ns = 'a,b,c'",
        "'abcdef'[1:4], 'abcdef'[::-1], 'abcdef'[-2:], 'äöü'[1] => bcd fedcba ef ö
         xs[1:3], (1, 2, 3)[::2], vec(1, 2, 3)[:2], xs[::-2] => [2, 3] (1, 3) (1, 2) [4, 2]
         xs[9:], [''[1:], 'abc'[2:1]] => [] [\"\", \"\"]
         2 in (1, 2), 'bc' in 'abc', 3 in vec(1, 2), 'a' in d => True True False True
         [1] in [[1], 2], (1, 2) in [[1, 2]], [2] in d.values() => True False True
         s.split(','), s.split(',', 1), s.split(',', 0) => [\"a\", \"b\", \"c\"] [\"a\", \"b,c\"] [\"a,b,c\"]
         ' a  b '.split(), 'a\\nb'.splitlines(), ''.split() => [\"a\", \"b\"] [\"a\", \"b\"] []
         [','.join([])], '-'.join(s), '-'.join([1, 'b']) => [\"\"] a-,-b-,-c 1-b
         s.replace(',', ''), s.replace(',', '--'), s.replace('x', 'y') => abc a--b--c a,b,c
         sorted([(2, 'b'), (1, 'z'), (2, 'a'), (2,)]) => [(1, \"z\"), (2,), (2, \"a\"), (2, \"b\")]
         sorted([[2, [1]], [2, [0, 5]], vec(1, 9)]) => [(1, 9), [2, [0, 5]], [2, [1]]]
         min((3, 'a'), (3, 'B')), max([[1, 2], [1, 3]]), min([], default=7) => (3, \"B\") [1, 3] 7
         sum([[1], [2, 3]], []), sum(['a', 'b'], ''), sum([]) => [1, 2, 3] ab 0
         sum([vec(1, 2), vec(3, 4)]), sum([1, 2], start=10) => (4, 6) 13
         list(zip(xs, 'ab')), list(enumerate('ab', 1)) => [(1, \"a\"), (2, \"b\")] [(1, \"a\"), (2, \"b\")]
         dict([('x', 1), ('y', 2)]), dict({'x': 1}, x=3) => {\"x\": 1, \"y\": 2} {\"x\": 3}
         [*xs[:2], *'ab', *(5,)], max(*xs, 9) => [1, 2, \"a\", \"b\", 5] 9",
    );
    let s = "\
import random
a = [1]
b = a
a += 'xy'
a += (2, 3)
b.extend(b)
t = 'p'
t += 'q'
t += 1
u = (1,)
u += (2,)
d = {'k': 1}
d.update(d)
d.update({'j': 2}, )
d.update([('i', 3)])
print(a is b, a, t, u, d)
print(random.choice('zzz'), random.choice({'k': 1}), random.choice((4, 4)))
print(sorted(random.sample('abc', 3)), len(random.sample([1, 2, 3], 2)))";
    let s = s.replace("a is b", "a == b");
    let (scene, done) = run(&s);
    done.unwrap();
    assert_eq!(
        scene.said,
        [
            "True [1, \"x\", \"y\", 2, 3, 1, \"x\", \"y\", 2, 3] pq1 (1, 2) {\"k\": 1, \"j\": 2, \"i\": 3}",
            "z k 4",
            "[\"a\", \"b\", \"c\"] 2",
        ]
    );
}

/// A dict that is its own key would be looked through while it is changed.
#[test]
fn a_list_is_no_key_and_may_hold_itself() {
    for source in [
        "d = {}\nd[d] = 1",
        "d = {'a': 1}\nd.setdefault(d, 1)",
        "d = {'a': 1}\nd.update({(1, [2]): 3})",
        "d = {[1]: 2}",
        "d = dict([([1], 2)])",
        "d = {x: 1 for x in [[1], [2]]}",
    ] {
        let why = wrong(source);
        assert!(why.contains("cannot be the key"), "{source}: {why}");
    }
    let s = "\
d = {'a': 1}
d['b'] = d
print(d.pop(d, 5), d.get(d, 6), d in d, d in d.values(), d.setdefault('a', 9))
d.update(d)
d.update([('c', d)])
del_ = d.pop('b')
print(len(d), del_ == d)
xs = [3, 1]
xs.sort()
xs.append(xs)
print(xs.index(xs), xs.count(xs), xs in xs)
xs.remove(xs)
xs.add(xs)
xs.add(xs)
print(len(xs))";
    let (scene, done) = run(s);
    done.unwrap();
    assert_eq!(scene.said, ["5 6 False True 1", "2 True", "2 1 True", "3"]);
    let why = wrong("xs = [1]\nxs.append(xs)\nxs.sort()");
    assert!(why.contains("cannot be sorted"), "{why}");
}

fn checked(source: &str) -> Vec<String> {
    let mut registry = OperatorRegistry::new();
    crate::register_builtin(&mut registry);
    let program = Program::parse(source).unwrap_or_else(|m| panic!("{m}\n{source}"));
    let also: &[Listed] = &[("object.mode_set", "", &[("mode", "")])];
    let told = program.check(&registry, also);
    told.iter().map(Mistake::to_string).collect()
}

/// Everything wrong is told at once, before anything is run.
#[test]
fn a_script_is_looked_over_before_it_runs() {
    let s = "\
legs = 4
for i in range(leg):
    kreate.ops.object.add_primitve(shape='cube')
    kreate.ops.object.add_primitive(shape='cubee', siz=1, location=(0, 0, 90deg))
    kreate.ops.object.set_transform(object='Cube', location=(0, 1))
def f():
    return add_primitive(shape='cube')
print(sqt(4), math.cosine(1), legs.apend(1))
kreate.ops.object.delete
kreate.ops.object.mode_set(mod='edit')
kreate.ops.object.rename(cube)";
    let told = checked(s);
    let says = |line: usize, part: &str| {
        let start = format!("line {line},");
        assert!(
            told.iter()
                .any(|m| m.starts_with(&start) && m.contains(part)),
            "line {line}, {part}:\n{}",
            told.join("\n")
        );
    };
    says(2, "`leg` has no value: did you mean legs?");
    says(3, "did you mean object.add_primitive");
    says(4, "one of plane, cube");
    says(4, "no parameter `siz`: did you mean size?");
    says(4, "a length");
    says(5, "three numbers");
    says(7, "did you mean kreate.ops.object.add_primitive");
    says(8, "`sqt`: did you mean sqrt");
    says(8, "math has no `cosine`");
    says(8, "nothing has `.apend()`: did you mean append?");
    says(9, "called with brackets");
    says(10, "did you mean mode?");
    says(11, "takes each value by its name");
    says(11, "a text is written in quotes, \"cube\"");
}

#[test]
fn a_script_with_nothing_wrong_has_nothing_told() {
    let s = "\
import math, random
top = kreate.ops.object.add_primitive(shape='cube', size=1m, location=[0, 0, 75cm])
def leg(x, y, size=None):
    n = kreate.ops.object.add_primitive(shape='Cylinder', location=(x, y, 0.35))
    kreate.ops.object.set_transform(object=n, scale=(0.05, 0.05, 0.35))
    return n
w, d = size(top).x, size(top)[1]
legs = [leg(sx * w / 2, sy * d / 2) for sx in (-1, 1) for sy in (-1, 1)]
for i, name in enumerate(legs):
    kreate.ops.object.rename(object=name, name=f'Leg_{i + 1:02d}')
    if exists(name) and random.random() < 2 and math.pi > e:
        print(name, center(name), len(objects('Leg*')))
points = [(math.cos(a / 8 * tau), math.sin(a / 8 * tau)) for a in range(8)]
kreate.ops.draft.line(points=[(0, 0), (10mm, 2cm)])
kreate.ops.object.mode_set(mode='edit')
object.select(name='Leg_01')
kreate.ops.mesh.select_set(mode='face', elements=[0, 1])
extra = dict(name='x')
kreate.ops.object.rename(**extra)";
    assert_eq!(checked(s), Vec::<String>::new());
}
