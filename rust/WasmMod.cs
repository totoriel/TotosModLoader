using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Linq.Expressions;
using System.Reflection;
using System.Text;
using System.Threading;
using TotosModLoader.Scripting;

namespace TotosModLoader.Rust
{
    /// <summary>What a mod can ask the game for. Keep in step with rust/toto/src/ffi.rs.</summary>
    internal enum Op
    {
        Log = 1, Panic, ModInfo, Find, Class, Get, Set, Call, New, Index, SetIndex, Len, Items, Text, Number,
        TypeName, Is, Same, AsClass, Listen, Component, AddComponent, GameObject, Child, Children, Destroy,
        Make, Asset, OnScene, OnKey, Watch, Hook, Setting, ReadFile, WriteFile, Random, Scene, Key, ClassName, ClassOf,
    }

    /// <summary>Unwinds the mod's code after a call inside it crashed (it's reported once, at the outermost call).</summary>
    internal sealed class ModCrashed : Exception
    {
        public ModCrashed() : base("The mod stopped.") { }
    }

    /// <summary>
    /// One Rust mod's code and what it holds: its objects, its functions the game calls, and
    /// what it asked the game to do. A panic or a crash stops the mod (as panics do in
    /// Rust) until a new build arrives. Doesn't need Unity: the game's world is the
    /// subclass's (RustMod in the game, a stand-in in the tests).
    /// </summary>
    internal abstract class WasmMod : IHookOwner
    {
        protected WasmEngine Engine;
        protected readonly Handles Handles = new Handles();
        protected readonly IStructs Structs;
        protected readonly Conversions Convert;
        private readonly System.Random random = new System.Random();

        /// <summary>Taken away when the mod stops: listeners on the game's events.</summary>
        protected readonly List<Action> Undo = new List<Action>();

        private byte[] pending = new byte[0];
        private int generation;
        private string panicMessage;
        private string crashReason;
        private bool crashed;
        private int thread;
        private bool warnedThread;
        private readonly HashSet<string> warnedBusy = new HashSet<string>();

        protected WasmMod(IStructs structs)
        {
            Structs = structs;
            Convert = new Conversions(MakeDelegate);
        }

        public abstract string Name { get; }

        /// <summary>The mod's folder (where mod.wasm is).</summary>
        public abstract string Folder { get; }

        public object Sync => this;

        public bool Running => Engine != null && !crashed;

        /// <summary>How many of the game's objects the mod holds right now.</summary>
        public int HeldObjects => Handles.Count;

        /// <summary>0 information, 1 warning, 2 error.</summary>
        protected abstract void Say(int level, string text);

        /// <summary>What needs the game's world (Unity): finding objects, components, keys…</summary>
        protected abstract object World(Op op, object[] args);

        protected abstract object Setting(string key, object fallback, string description);

        /// <summary>Takes back what the mod did that would outlive it (the subclass's part).</summary>
        protected abstract void Clean();

        // --- Starting and stopping ---

        /// <summary>Starts the mod's code: false if it couldn't (and the log says why).</summary>
        protected bool Start(byte[] wasm, double time)
        {
            generation++;
            crashed = false;
            crashReason = null;
            panicMessage = null;
            warnedThread = false;
            warnedBusy.Clear();
            Handles.Clear();
            thread = Thread.CurrentThread.ManagedThreadId;
            try
            {
                Engine = new WasmEngine(wasm, Op, Take, Release);
            }
            catch (LoadProblem e)
            {
                Engine = null;
                Say(2, e.Message);
                return false;
            }
            catch (Exception e)
            {
                Engine = null;
                Say(2, "mod.wasm couldn't start: " + Members.Inner(e));
                return false;
            }
            return Enter("main", () => Engine.Main(time));
        }

        /// <summary>Stops the mod and takes back everything it did.</summary>
        public void Stop()
        {
            generation++;
            Hooks.Remove(this);
            foreach (var undo in Undo)
            {
                try
                {
                    undo();
                }
                catch (Exception)
                {
                    // What it was on is gone.
                }
            }
            Undo.Clear();
            Clean();
            Engine = null;
            Handles.Clear();
        }

        // --- Calling the mod ---

        /// <summary>
        /// Runs the mod's code (<paramref name="body"/> calls one of its functions). False if
        /// it isn't running or it crashed; a crash stops the mod and says why.
        /// </summary>
        protected bool Enter(string where, Action body)
        {
            if (Engine == null || crashed)
            {
                return false;
            }
            if (Thread.CurrentThread.ManagedThreadId != thread)
            {
                if (!warnedThread)
                {
                    warnedThread = true;
                    Say(1, where + " was skipped: the game ran it on another thread, and the mod only runs on the game's main one.");
                }
                return false;
            }
            lock (Sync)
            {
                var engine = Engine;
                try
                {
                    body();
                    return true;
                }
                catch (Exception e)
                {
                    if (!crashed)
                    {
                        crashed = true;
                        crashReason = (e is ModCrashed ? "it stopped" : panicMessage != null ? Panic(panicMessage) : WasmEngine.Explain(e)).TrimEnd('.');
                    }
                    if (engine.Depth > 0)
                    {
                        // Inside another call of the mod's: that one stops too.
                        throw new ModCrashed();
                    }
                    Say(2, "The mod stopped in " + where + ": " + crashReason + ". Save a fix to start it again.");
                    Stop();
                    return false;
                }
            }
        }

        private static string Panic(string message)
        {
            // "panicked at src\lib.rs:12:5:\nmessage" on one line, with the path as the launcher shows it.
            var lines = message.Replace("\r", "").Split('\n').Where(l => l.Length > 0).ToArray();
            if (lines.Length > 0)
            {
                lines[0] = lines[0].Replace('\\', '/');
            }
            return string.Join(" ", lines).TrimEnd('.');
        }

        /// <summary>Calls one of the mod's functions; <paramref name="ran"/> is false when it couldn't (stopped, or already running).</summary>
        public object Invoke(Callback f, string where, object[] args, out bool ran)
        {
            object answer = null;
            bool busy = false;
            ran = Enter(where, () =>
            {
                var writer = new WireWriter(Handles, Structs);
                writer.List(args);
                pending = writer.ToArray();
                long packed = Engine.Call(f.Id, pending.Length);
                if (packed == -1)
                {
                    busy = true;
                    return;
                }
                int ptr = (int)(packed >> 32);
                int len = (int)(packed & 0xffffffff);
                answer = new WireReader(Engine.Read(ptr, len), Handles, Structs).Value();
            });
            if (busy)
            {
                ran = false;
                if (warnedBusy.Add(where))
                {
                    Say(1, where + " was skipped: it ran while the same function was already running (a function can't run inside itself).");
                }
            }
            return answer;
        }

        /// <summary>Calls one of the mod's functions and gives its answer as <paramref name="type"/>.</summary>
        public object InvokeAs(Callback f, string where, object[] args, Type type)
        {
            object answer = Invoke(f, where, args, out bool ran);
            if (type == typeof(void))
            {
                return null;
            }
            if (ran)
            {
                try
                {
                    return Convert.To(answer, type);
                }
                catch (WireProblem e)
                {
                    Say(2, where + ": " + e.Message);
                }
            }
            return type.IsValueType ? Activator.CreateInstance(type) : null;
        }

        public int Generation => generation;

        /// <summary>A value from the mod as <paramref name="type"/> (throws WireProblem).</summary>
        public object ConvertTo(object value, Type type) => Convert.To(value, type);

        public void Report(string where, Exception error)
        {
            if (error is ModCrashed)
            {
                return;
            }
            Say(2, where + ": " + Members.Inner(error));
        }

        // --- What the mod calls ---

        private void Take(int ptr)
        {
            Engine?.Write(ptr, pending);
            pending = new byte[0];
        }

        private void Release(int ptr, int count)
        {
            if (Engine == null)
            {
                return;
            }
            foreach (int handle in Engine.ReadInts(ptr, count))
            {
                Handles.Release(handle);
            }
        }

        private int Op(int code, int ptr, int len)
        {
            try
            {
                var args = new WireReader(Engine.Read(ptr, len), Handles, Structs).List();
                object result = Run((Op)code, args);
                if (crashed)
                {
                    // A call inside this one crashed (the game's code may have caught the error).
                    throw new ModCrashed();
                }
                var writer = new WireWriter(Handles, Structs);
                writer.Value(result);
                pending = writer.ToArray();
                return pending.Length;
            }
            catch (Exception e)
            {
                if (crashed || e is ModCrashed)
                {
                    throw new ModCrashed();
                }
                string message = e is WireProblem || e is ScriptProblem ? e.Message : Members.Inner(e);
                pending = Encoding.UTF8.GetBytes(message);
                return -pending.Length - 1;
            }
        }

        private static T Arg<T>(object[] args, int i, string what)
        {
            if (i < args.Length && args[i] is T value)
            {
                return value;
            }
            if (i < args.Length && args[i] == null && !typeof(T).IsValueType)
            {
                return default;
            }
            throw new WireProblem("Expected " + what + ", got " + Conversions.Describe(i < args.Length ? args[i] : null) + ".");
        }

        private static object Target(object[] args, out Type type)
        {
            var target = args.Length > 0 ? args[0] : null;
            switch (target)
            {
                case null:
                    throw new WireProblem("That's null: there's nothing there.");
                case ClassRef c:
                    type = c.Type;
                    return null;
                default:
                    type = target.GetType();
                    return target;
            }
        }

        private object Run(Op op, object[] args)
        {
            switch (op)
            {
                case Rust.Op.Log:
                    Say((int)Arg<long>(args, 0, "a level"), Arg<string>(args, 1, "text") ?? "");
                    return null;
                case Rust.Op.Panic:
                    panicMessage = Arg<string>(args, 0, "text");
                    return null;
                case Rust.Op.ModInfo:
                    return new WireList(new object[] { Name, Folder ?? "" });
                case Rust.Op.Class:
                {
                    string name = Arg<string>(args, 0, "a class name");
                    try
                    {
                        return new ClassRef(Types.Find(name));
                    }
                    catch (ScriptProblem) when (!Arg<bool>(args, 1, "true or false"))
                    {
                        return null;
                    }
                }
                case Rust.Op.Get:
                {
                    var target = Target(args, out var type);
                    return Members.Get(target, type, Arg<string>(args, 1, "a name"));
                }
                case Rust.Op.Set:
                {
                    var target = Target(args, out var type);
                    Members.Set(target, type, Arg<string>(args, 1, "a name"), args.Length > 2 ? args[2] : null, Convert);
                    return null;
                }
                case Rust.Op.Call:
                {
                    var target = Target(args, out var type);
                    return Members.Call(target, type, Arg<string>(args, 1, "a name"), Arg<WireList>(args, 2, "arguments").Items, Convert);
                }
                case Rust.Op.New:
                    return Members.New(Arg<ClassRef>(args, 0, "a class").Type, Arg<WireList>(args, 1, "arguments").Items, Convert);
                case Rust.Op.Index:
                    return Members.Index(Target(args, out _), args.Length > 1 ? args[1] : null, Convert);
                case Rust.Op.SetIndex:
                    Members.SetIndex(Target(args, out _), args.Length > 1 ? args[1] : null, args.Length > 2 ? args[2] : null, Convert);
                    return null;
                case Rust.Op.Len:
                    return (long)Members.Count(Target(args, out _));
                case Rust.Op.Items:
                    return new WireList(Members.Items(Target(args, out _)));
                case Rust.Op.Text:
                    return args.Length > 0 && args[0] is ClassRef text ? text.Type.FullName : args.Length > 0 ? args[0]?.ToString() ?? "null" : "null";
                case Rust.Op.Number:
                {
                    var value = Target(args, out _);
                    if (value is Enum)
                    {
                        return System.Convert.ToInt64(value);
                    }
                    if (value is IConvertible)
                    {
                        try
                        {
                            return System.Convert.ToDouble(value);
                        }
                        catch (Exception)
                        {
                            // Not a number after all.
                        }
                    }
                    throw new WireProblem("Expected a number, got " + Conversions.Describe(value) + ".");
                }
                case Rust.Op.TypeName:
                    return args.Length > 0 && args[0] is ClassRef ? "class" : args.Length > 0 && args[0] != null ? Types.Short(args[0].GetType()) : "null";
                case Rust.Op.Is:
                {
                    var value = args.Length > 0 ? args[0] : null;
                    return value != null && Types.Find(Arg<string>(args, 1, "a class name")).IsInstanceOfType(value);
                }
                case Rust.Op.Same:
                {
                    object a = args.Length > 0 ? args[0] : null, b = args.Length > 1 ? args[1] : null;
                    return ReferenceEquals(a, b) || (a != null && a.Equals(b));
                }
                case Rust.Op.AsClass:
                    return args.Length > 0 && args[0] is Type t ? new ClassRef(t)
                        : throw new WireProblem("Expected a class, got " + Conversions.Describe(args.Length > 0 ? args[0] : null) + ".");
                case Rust.Op.ClassName:
                    return Arg<ClassRef>(args, 0, "a class").Type.FullName?.Replace('+', '.');
                case Rust.Op.ClassOf:
                    return new ClassRef(Target(args, out var own) == null ? typeof(Type) : own);
                case Rust.Op.Listen:
                    Listen(args.Length > 0 ? args[0] : null, Arg<string>(args, 1, "an event name"), Arg<Callback>(args, 2, "a function"));
                    return null;
                case Rust.Op.Hook:
                {
                    string target = Arg<string>(args, 0, "\"Class.Method\"");
                    bool after = Arg<bool>(args, 2, "true or false");
                    var fn = new WasmHookFunction(this, Arg<Callback>(args, 1, "a function"), (after ? "after" : "before") + "(\"" + target + "\")");
                    return (long)Hooks.Add(this, target, fn, after);
                }
                case Rust.Op.Setting:
                    return Setting(Arg<string>(args, 0, "a name"), args.Length > 1 ? args[1] : null, Arg<string>(args, 2, "a description"));
                case Rust.Op.ReadFile:
                    try
                    {
                        return File.ReadAllBytes(InFolder(Arg<string>(args, 0, "a path")));
                    }
                    catch (IOException e)
                    {
                        throw new WireProblem(e.Message);
                    }
                    catch (UnauthorizedAccessException e)
                    {
                        throw new WireProblem(e.Message);
                    }
                case Rust.Op.WriteFile:
                {
                    string path = InFolder(Arg<string>(args, 0, "a path"));
                    try
                    {
                        Directory.CreateDirectory(Path.GetDirectoryName(path) ?? ".");
                        File.WriteAllBytes(path, Arg<byte[]>(args, 1, "bytes") ?? new byte[0]);
                    }
                    catch (IOException e)
                    {
                        throw new WireProblem(e.Message);
                    }
                    catch (UnauthorizedAccessException e)
                    {
                        throw new WireProblem(e.Message);
                    }
                    return null;
                }
                case Rust.Op.Random:
                    return random.NextDouble();
                default:
                    return World(op, args);
            }
        }

        private string InFolder(string path)
        {
            if (string.IsNullOrEmpty(path))
            {
                throw new WireProblem("No path given.");
            }
            return Path.IsPathRooted(path) ? path : Path.Combine(Folder ?? ".", path);
        }

        /// <summary>
        /// listen(): a Unity event (with AddListener and RemoveListener), or a C# event by name.
        /// The listener comes off when the mod stops.
        /// </summary>
        private void Listen(object target, string name, Callback fn)
        {
            if (target == null)
            {
                throw new WireProblem("listen() needs an event, not null.");
            }
            if (name == null)
            {
                var type = target.GetType();
                var add = type.GetMethod("AddListener");
                var remove = type.GetMethod("RemoveListener");
                if (add == null || remove == null || add.GetParameters().Length != 1)
                {
                    throw new WireProblem("listen() needs one of the game's events, like a button's onClick, not "
                        + Conversions.Describe(target) + ". For a C# event, use obj.listen(\"Name\", …).");
                }
                var listener = MakeDelegate(fn, add.GetParameters()[0].ParameterType);
                add.Invoke(target, new object[] { listener });
                Undo.Add(() => remove.Invoke(target, new object[] { listener }));
                return;
            }
            var owner = target is ClassRef c ? c.Type : target.GetType();
            var instance = target is ClassRef ? null : target;
            EventInfo info = null;
            for (var t = owner; t != null && info == null; t = t.BaseType)
            {
                info = t.GetEvent(name, BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly
                    | (instance == null ? BindingFlags.Static : BindingFlags.Instance | BindingFlags.Static));
            }
            if (info == null)
            {
                throw new WireProblem(Types.Short(owner) + " has no event called “" + name + "”.");
            }
            var handler = MakeDelegate(fn, info.EventHandlerType);
            var addMethod = info.GetAddMethod(true);
            var removeMethod = info.GetRemoveMethod(true);
            addMethod.Invoke(addMethod.IsStatic ? null : instance, new object[] { handler });
            Undo.Add(() => removeMethod.Invoke(removeMethod.IsStatic ? null : instance, new object[] { handler }));
        }

        // --- The mod's functions as C# delegates ---

        private sealed class DelegateTarget
        {
            public WasmMod Mod;
            public int Generation;
            public Callback Fn;
            public Type Returns;
            public string Where;

            public object Run(object[] args) =>
                Mod.generation != Generation
                    ? (Returns != typeof(void) && Returns.IsValueType ? Activator.CreateInstance(Returns) : null)
                    : Mod.InvokeAs(Fn, Where, args, Returns);
        }

        private static readonly MethodInfo RunDelegate = typeof(DelegateTarget).GetMethod(nameof(DelegateTarget.Run));

        /// <summary>A delegate of <paramref name="type"/> that calls one of the mod's functions (it does nothing once the mod stopped).</summary>
        private Delegate MakeDelegate(Callback fn, Type type)
        {
            var invoke = type.GetMethod("Invoke");
            var parameters = invoke.GetParameters().Select(p => Expression.Parameter(p.ParameterType, p.Name)).ToArray();
            var args = Expression.NewArrayInit(typeof(object), parameters.Select(p => (Expression)Expression.Convert(p, typeof(object))));
            var target = new DelegateTarget
            {
                Mod = this,
                Generation = generation,
                Fn = fn,
                Returns = invoke.ReturnType,
                Where = "a function given to " + Types.Short(type),
            };
            Expression body = Expression.Call(Expression.Constant(target), RunDelegate, args);
            body = invoke.ReturnType == typeof(void)
                ? (Expression)Expression.Block(typeof(void), body)
                : Expression.Convert(body, invoke.ReturnType);
            return Expression.Lambda(type, body, parameters).Compile();
        }
    }

    /// <summary>
    /// A mod's function hooked with before() or after() (shared/Hooks.cs runs it). It gets
    /// the object, the arguments and (after) the result, and answers with a list: skip
    /// the method?, a result?, the result, and the arguments it changed as [index, value].
    /// </summary>
    internal sealed class WasmHookFunction : IHookFunction
    {
        private readonly WasmMod mod;
        private readonly Callback fn;
        private readonly string where;
        private readonly int generation;

        public WasmHookFunction(WasmMod mod, Callback fn, string where)
        {
            this.mod = mod;
            this.fn = fn;
            this.where = where;
            generation = mod.Generation;
        }

        public HookOutcome Run(object instance, object[] args, MethodBase method, object result, bool after)
        {
            if (mod.Generation != generation)
            {
                return default;
            }
            var returns = method is MethodInfo info ? info.ReturnType : typeof(void);
            var given = new object[] { instance, new WireList(args ?? new object[0]), after && returns != typeof(void) ? result : null, after };
            if (!(mod.Invoke(fn, where, given, out bool ran) is WireList answer) || !ran || answer.Items.Length < 4)
            {
                return default;
            }
            var outcome = new HookOutcome { Skip = !after && answer.Items[0] is bool skip && skip };
            if (answer.Items[1] is bool has && has && returns != typeof(void))
            {
                outcome.HasResult = true;
                outcome.Result = mod.ConvertTo(answer.Items[2], returns);
            }
            if (answer.Items[3] is WireList changed && changed.Items.Length > 0 && args != null)
            {
                var parameters = method.GetParameters();
                outcome.Changed = new bool[args.Length];
                foreach (var item in changed.Items)
                {
                    if (item is WireList pair && pair.Items.Length == 2 && pair.Items[0] is long index
                        && index >= 0 && index < args.Length && index < parameters.Length
                        && (!after || parameters[index].ParameterType.IsByRef))
                    {
                        args[index] = mod.ConvertTo(pair.Items[1], parameters[index].ParameterType);
                        outcome.Changed[index] = true;
                    }
                }
            }
            return outcome;
        }
    }
}
