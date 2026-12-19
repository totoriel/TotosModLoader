using System;
using System.Collections.Generic;
using System.Numerics;
using IronPython.Runtime.Exceptions;
using IronPython.Runtime.Operations;

namespace TotosModLoader.Python
{
    /// <summary>
    /// start(): Python generators the runtime steps through. What one yields says when to
    /// carry on: a number of seconds (wait(2) is just 2.0), nothing for the next frame, or
    /// wait_until(test). Doesn't need Unity: the host passes the time in.
    /// </summary>
    internal sealed class PyRoutines
    {
        private sealed class Routine
        {
            public object Generator;
            public double Due;
            public object Until;
            public object Next;
        }

        private readonly List<Routine> running = new List<Routine>();

        public int Count => running.Count;

        /// <summary>Its first part runs on the next tick.</summary>
        public void Start(object generator, double now) => running.Add(new Routine { Generator = generator, Due = now });

        public void Clear() => running.Clear();

        /// <summary>Steps every routine whose wait is over.</summary>
        public void Tick(double now, IPyOwner owner)
        {
            for (int i = 0; i < running.Count; i++)
            {
                var routine = running[i];
                var ops = owner.Ops;
                if (routine.Due > now || ops == null)
                {
                    continue;
                }
                bool done = false;
                lock (owner.Sync)
                {
                    try
                    {
                        if (routine.Until != null)
                        {
                            object ready = ops.Invoke(routine.Until);
                            if (!PythonOps.IsTrue(ready))
                            {
                                continue;
                            }
                            routine.Until = null;
                        }
                        routine.Next = routine.Next ?? ops.GetMember(routine.Generator, "__next__");
                        object yielded = ops.Invoke(routine.Next);
                        routine.Due = now;
                        switch (yielded)
                        {
                            case WaitUntil until:
                                routine.Until = until.Test;
                                break;
                            case double seconds:
                                routine.Due = now + Math.Max(0, seconds);
                                break;
                            case int seconds:
                                routine.Due = now + Math.Max(0, seconds);
                                break;
                            case float seconds:
                                routine.Due = now + Math.Max(0, seconds);
                                break;
                            case BigInteger _:
                                routine.Due = double.MaxValue;
                                break;
                        }
                    }
                    catch (StopIterationException)
                    {
                        done = true;
                    }
                    catch (Exception e)
                    {
                        done = true;
                        owner.Report("start", e);
                    }
                }
                if (done)
                {
                    running.RemoveAt(i--);
                }
            }
        }
    }

    /// <summary>What wait_until(test) gives: a routine carries on once test() is true.</summary>
    public sealed class WaitUntil
    {
        public readonly object Test;

        public WaitUntil(object test) => Test = test;
    }
}
