using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using IronPython.Hosting;
using Microsoft.Scripting;
using Microsoft.Scripting.Hosting;
using TotosModLoader.Scripting;

namespace TotosModLoader.Python
{
    /// <summary>
    /// Python engines (IronPython) for mods: each mod gets its own, made again when it
    /// reloads, so modules and globals never carry over. Doesn't need Unity (for tests).
    /// </summary>
    internal static class PyEngine
    {
        private static string prelude;

        /// <summary>prelude.py, built into this DLL.</summary>
        public static string Prelude
        {
            get
            {
                if (prelude == null)
                {
                    var assembly = typeof(PyEngine).Assembly;
                    string name = assembly.GetManifestResourceNames().First(n => n.EndsWith("prelude.py", StringComparison.Ordinal));
                    using (var reader = new StreamReader(assembly.GetManifestResourceStream(name), Encoding.UTF8))
                    {
                        prelude = reader.ReadToEnd();
                    }
                }
                return prelude;
            }
        }

        /// <summary>
        /// A new engine: imports look in <paramref name="paths"/> (the mod's folder, then the
        /// standard library), print goes to <paramref name="say"/>, the assemblies' classes can
        /// be imported, and the prelude's functions are there for every file.
        /// </summary>
        public static ScriptEngine Create(IEnumerable<string> paths, IEnumerable<Assembly> assemblies,
            Action<string> say, Action<string> sayWarning, object api)
        {
            // Frames: sys._getframe, which parts of the standard library (warnings, logging) use.
            var engine = IronPython.Hosting.Python.CreateEngine(new Dictionary<string, object> { ["Frames"] = true });
            engine.SetSearchPaths(paths.Where(p => !string.IsNullOrEmpty(p)).ToList());
            engine.Runtime.IO.SetOutput(new LineWriter(say), Encoding.UTF8);
            engine.Runtime.IO.SetErrorOutput(new LineWriter(sayWarning), Encoding.UTF8);
            foreach (var assembly in assemblies)
            {
                try
                {
                    engine.Runtime.LoadAssembly(assembly);
                }
                catch (Exception)
                {
                    // One whose classes can't be read: the rest still work.
                }
            }
            engine.GetBuiltinModule().SetVariable("_api", api);
            engine.CreateScriptSourceFromString(Prelude, "runtime.py", SourceCodeKind.File).Execute(engine.CreateScope());
            return engine;
        }

        /// <summary>A module's globals: __name__ and __file__ as Python sets them.</summary>
        public static ScriptScope Module(ScriptEngine engine, string name, string file)
        {
            var scope = engine.CreateScope();
            scope.SetVariable("__name__", name);
            if (file != null)
            {
                scope.SetVariable("__file__", file);
            }
            return scope;
        }

        /// <summary>
        /// Runs one of the mod's files. Errors name it by its path in the mod ("main.py"), so
        /// the launcher can find it.
        /// </summary>
        public static void Run(ScriptEngine engine, ScriptScope scope, string dir, string relative)
        {
            string code = File.ReadAllText(Path.Combine(dir, relative));
            engine.CreateScriptSourceFromString(code, relative, SourceCodeKind.File).Execute(scope);
        }

        /// <summary>
        /// Runs a line (or lines) from the console. An expression gives its value, so
        /// find("Hud") shows what it found; statements give nothing (returns false).
        /// </summary>
        public static bool Evaluate(ScriptEngine engine, ScriptScope scope, string code, out object value)
        {
            CompiledCode compiled;
            bool expression = true;
            try
            {
                compiled = engine.CreateScriptSourceFromString(code, "console", SourceCodeKind.Expression).Compile();
            }
            catch (SyntaxErrorException)
            {
                expression = false;
                compiled = engine.CreateScriptSourceFromString(code, "console", SourceCodeKind.Statements).Compile();
            }
            value = compiled.Execute(scope);
            return expression;
        }

        /// <summary>An error as Python shows it: the traceback, then what went wrong.</summary>
        public static string Describe(ScriptEngine engine, Exception error, string dir = null)
        {
            if (error is TargetInvocationException && error.InnerException != null)
            {
                error = error.InnerException;
            }
            if (engine != null)
            {
                try
                {
                    // Without the runtime's own steps (prelude.py): they're not the modder's.
                    var lines = engine.GetService<ExceptionOperations>().FormatException(error).TrimEnd()
                        .Split('\n')
                        .Select(l => l.TrimEnd('\r'))
                        .Where(l => !IsFrame(l) || !(l.Contains("File \"runtime.py\"") || l.EndsWith(", line unknown, in <module>", StringComparison.Ordinal)));
                    string text = string.Join("\n", lines);
                    if (!string.IsNullOrEmpty(dir))
                    {
                        // The mod's other files by their path in the mod, like main.py.
                        text = text.Replace("File \"" + dir.TrimEnd('/', '\\') + Path.DirectorySeparatorChar, "File \"")
                            .Replace("File \"" + dir.TrimEnd('/', '\\') + "/", "File \"");
                    }
                    return text;
                }
                catch (Exception)
                {
                    // Not one Python knows: its message is enough.
                }
            }
            return error.Message;
        }

        /// <summary>
        /// The console's error: what went wrong, and where, unless it was the line itself
        /// (its traceback would only say "console, line 1").
        /// </summary>
        public static string Brief(ScriptEngine engine, Exception error)
        {
            var lines = Describe(engine, error).Split('\n').ToList();
            bool onlyConsole = lines.Where(IsFrame).All(l => l.TrimStart().StartsWith("File \"console\"", StringComparison.Ordinal));
            if (onlyConsole)
            {
                // What went wrong, which may take more than one line.
                int last = lines.FindLastIndex(l => IsFrame(l) || l.StartsWith("Traceback", StringComparison.Ordinal));
                string what = string.Join("\n", lines.Skip(last + 1)).Trim('\n');
                return what.Length > 0 ? what : error.Message;
            }
            return string.Join("\n", lines.Where(l => !l.StartsWith("Traceback", StringComparison.Ordinal)));
        }

        private static bool IsFrame(string line) => line.StartsWith("  File \"", StringComparison.Ordinal);
    }
}
