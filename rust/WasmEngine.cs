using System;
using System.IO;
using System.Linq;
using System.Reflection;
using Wacs.Core;
using Wacs.Core.Runtime;
using Wacs.Core.Runtime.Types;

namespace TotosModLoader.Rust
{
    /// <summary>A mod.wasm the runtime can't start, and why, in words.</summary>
    internal sealed class LoadProblem : Exception
    {
        public LoadProblem(string message) : base(message) { }
    }

    /// <summary>
    /// One mod's WebAssembly, run by WACS (a WebAssembly interpreter written in C#, so it
    /// works wherever the game does). It calls the mod's exported functions, and gives the
    /// mod three of the game's: op, take and release (see rust/toto/src/ffi.rs). Doesn't
    /// need Unity.
    /// </summary>
    internal sealed class WasmEngine
    {
        /// <summary>The newest contract between the toto crate and this runtime it knows.</summary>
        public const int Abi = 1;

        /// <summary>
        /// How many steps one call from the game may take before it's stopped: a mod stuck
        /// in a loop would otherwise freeze the game. Tens of seconds of work, far beyond
        /// what a frame's code needs.
        /// </summary>
        public static long Steps = 2_000_000_000;

        private readonly WasmRuntime runtime;
        private readonly MemoryInstance memory;
        private readonly Action<double> main;
        private readonly Func<int, int, long> call;
        private readonly Action<double, double> frame;

        /// <summary>How deep calls from the game are nested right now (0: the mod isn't running).</summary>
        public int Depth { get; private set; }

        public WasmEngine(byte[] wasm, Func<int, int, int, int> op, Action<int> take, Action<int, int> release)
        {
            runtime = new WasmRuntime();
            runtime.BindHostFunction<Func<int, int, int, int>>(("toto", "op"), op);
            runtime.BindHostFunction<Action<int>>(("toto", "take"), take);
            runtime.BindHostFunction<Action<int, int>>(("toto", "release"), release);
            Wacs.Core.Module module;
            try
            {
                using (var stream = new MemoryStream(wasm))
                {
                    module = BinaryModuleParser.ParseWasm(stream);
                }
            }
            catch (Exception e)
            {
                throw new LoadProblem("mod.wasm isn't WebAssembly the runtime can read (" + Members.Inner(e) + ").");
            }
            var imports = module.Imports.Select(i => (i.ModuleName, i.Name)).Where(i => i.ModuleName != "toto").ToList();
            if (imports.Count > 0)
            {
                var (from, name) = imports[0];
                throw new LoadProblem("mod.wasm needs “" + name + "” from “" + from + "”, which the game doesn't have."
                    + (from.Contains("wbindgen") || from == "env" ? " A crate made for web browsers (wasm-bindgen) can't run in the game."
                        : from.StartsWith("wasi") ? " Build for wasm32-unknown-unknown, not WASI." : ""));
            }
            ModuleInstance instance;
            try
            {
                instance = runtime.InstantiateModule(module);
            }
            catch (Exception e)
            {
                throw new LoadProblem("mod.wasm couldn't start: " + Members.Inner(e));
            }
            runtime.RegisterModule("mod", instance);
            if (!runtime.TryGetExportedMemory(("mod", "memory"), out memory))
            {
                throw new LoadProblem("mod.wasm has no memory to share with the game.");
            }
            var options = new InvokerOptions { SynchronousExecution = true, GasLimit = Steps };
            FuncAddr Export(string name) =>
                runtime.TryGetExportedFunction(("mod", name), out var addr)
                    ? addr
                    : throw new LoadProblem("mod.wasm has no " + name + ": put toto::entry!(main); in src/lib.rs.");
            int abi = runtime.CreateInvokerFunc<int>(Export("toto_abi"), options)();
            if (abi > Abi)
            {
                throw new LoadProblem("This mod needs a newer Rust runtime (it uses contract " + abi + "; this one knows " + Abi + "). Update Totoriel-RustRuntime.");
            }
            main = runtime.CreateInvokerAction<double>(Export("toto_main"), options);
            call = runtime.CreateInvokerFunc<int, int, long>(Export("toto_call"), options);
            frame = runtime.CreateInvokerAction<double, double>(Export("toto_frame"), options);
        }

        // --- The mod's memory ---

        private byte[] Data => memory.Data;

        public byte[] Read(int ptr, int len)
        {
            var data = Data;
            if (ptr < 0 || len < 0 || (long)ptr + len > data.Length)
            {
                throw new WireProblem("The mod pointed outside its memory.");
            }
            var bytes = new byte[len];
            Buffer.BlockCopy(data, ptr, bytes, 0, len);
            return bytes;
        }

        public void Write(int ptr, byte[] bytes)
        {
            var data = Data;
            if (ptr < 0 || (long)ptr + bytes.Length > data.Length)
            {
                throw new WireProblem("The mod pointed outside its memory.");
            }
            Buffer.BlockCopy(bytes, 0, data, ptr, bytes.Length);
        }

        public int[] ReadInts(int ptr, int count)
        {
            var bytes = Read(ptr, checked(count * 4));
            var ints = new int[count];
            Buffer.BlockCopy(bytes, 0, ints, 0, bytes.Length);
            return ints;
        }

        // --- Calling the mod ---

        public void Main(double time) => Run(() =>
        {
            main(time);
            return 0;
        });

        public void Frame(double time, double dt) => Run(() =>
        {
            frame(time, dt);
            return 0;
        });

        /// <summary>Calls one of the mod's functions with arguments it takes with take(): its answer's place in memory (high half) and length.</summary>
        public long Call(int id, int argsLength) => Run(() => call(id, argsLength));

        /// <summary>
        /// Runs a call into the mod. WACS can run one inside another (the game calls the mod,
        /// which asks the game for something, which calls the mod again), but leaves the
        /// inner call's result behind and the outer call's place lost: put both back.
        /// After a failure, the outermost call clears what the failed calls left behind.
        /// </summary>
        private T Run<T>(Func<T> body)
        {
            var context = runtime.ExecContext;
            int place = context.InstructionPointer;
            int stack = context.OpStack.Count;
            Depth++;
            try
            {
                return body();
            }
            catch (Exception) when (Depth == 1)
            {
                context.FlushCallStack();
                throw;
            }
            finally
            {
                Depth--;
                if (Depth > 0)
                {
                    while (context.OpStack.Count > stack)
                    {
                        context.OpStack.PopAny();
                    }
                    context.InstructionPointer = place;
                }
            }
        }

        /// <summary>What went wrong in the mod, in words: a trap, running too long, or the game's own error.</summary>
        public static string Explain(Exception error)
        {
            var e = error;
            while ((e is TargetInvocationException || e is AggregateException) && e.InnerException != null)
            {
                e = e.InnerException;
            }
            switch (e)
            {
                case Wacs.Core.Runtime.Exceptions.InsufficientGasException _:
                    return "it ran too long without giving the game a turn (a loop that never ends?)";
                case TrapException trap:
                    return "it crashed (" + trap.Message + ")";
                default:
                    return e.GetType().Name + ": " + e.Message;
            }
        }
    }
}
