using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using BepInEx.Logging;

namespace TotosModLoader.LiveEditor
{
    /// <summary>One request from the launcher, answered with <see cref="Reply"/> or <see cref="Fail"/>.</summary>
    internal sealed class Request
    {
        public Client Client;
        public long Id;
        public string Cmd;
        public Dictionary<string, object> Args;

        public void Reply(object result) =>
            Client.SendJson(new Dictionary<string, object> { ["id"] = Id, ["ok"] = result });

        public void Fail(string message) =>
            Client.SendJson(new Dictionary<string, object> { ["id"] = Id, ["error"] = message });
    }

    /// <summary>
    /// Waits for the launcher on 127.0.0.1 (never the network). One launcher at a time;
    /// a new connection replaces the old one.
    /// </summary>
    internal sealed class Server
    {
        public readonly string Token;
        public readonly ConcurrentQueue<Request> Requests = new ConcurrentQueue<Request>();
        private readonly ManualLogSource log;
        private TcpListener listener;
        private Client current;
        private volatile bool running;

        public Server(ManualLogSource log)
        {
            this.log = log;
            var bytes = new byte[24];
            using (var random = RandomNumberGenerator.Create())
            {
                random.GetBytes(bytes);
            }
            Token = BitConverter.ToString(bytes).Replace("-", "").ToLowerInvariant();
        }

        public int Start()
        {
            listener = new TcpListener(IPAddress.Loopback, 0);
            listener.Start();
            running = true;
            new Thread(AcceptLoop) { IsBackground = true, Name = "Live editor" }.Start();
            return ((IPEndPoint)listener.LocalEndpoint).Port;
        }

        public void Stop()
        {
            running = false;
            try
            {
                listener?.Stop();
            }
            catch (SocketException)
            {
            }
            Volatile.Read(ref current)?.Close();
        }

        /// <summary>Tells the launcher something changed (e.g. "scenes").</summary>
        public void Broadcast(string name) =>
            Volatile.Read(ref current)?.SendJson(new Dictionary<string, object> { ["event"] = name });

        private void AcceptLoop()
        {
            while (running)
            {
                TcpClient tcp;
                try
                {
                    tcp = listener.AcceptTcpClient();
                }
                catch (Exception)
                {
                    if (!running)
                    {
                        return;
                    }
                    Thread.Sleep(100);
                    continue;
                }
                var client = new Client(this, tcp, log);
                Interlocked.Exchange(ref current, client)?.Close();
                client.Start();
            }
        }

        internal void Dropped(Client client) => Interlocked.CompareExchange(ref current, null, client);
    }

    /// <summary>
    /// One launcher connection. Messages both ways are a 4-byte little-endian length, then
    /// one byte saying what follows: 1 = UTF-8 JSON, 2 = a picture of the game
    /// (request id, header length, JSON header, JPEG; id 0 for a streamed picture).
    /// </summary>
    internal sealed class Client
    {
        private const byte JsonKind = 1;
        private const byte FrameKind = 2;
        private const int MaxMessage = 4 * 1024 * 1024;
        private readonly Server server;
        private readonly TcpClient tcp;
        private readonly NetworkStream stream;
        private readonly ManualLogSource log;
        private readonly BlockingCollection<byte[]> outbox = new BlockingCollection<byte[]>(512);
        private int closed;
        private bool greeted;

        public Client(Server server, TcpClient tcp, ManualLogSource log)
        {
            this.server = server;
            this.tcp = tcp;
            this.log = log;
            tcp.NoDelay = true;
            stream = tcp.GetStream();
        }

        /// <summary>Whether the launcher went (or was replaced by another).</summary>
        public bool Closed => Volatile.Read(ref closed) == 1;

        public void Start()
        {
            new Thread(ReadLoop) { IsBackground = true, Name = "Live editor reader" }.Start();
            new Thread(WriteLoop) { IsBackground = true, Name = "Live editor writer" }.Start();
        }

        public void SendJson(object message)
        {
            byte[] json = Encoding.UTF8.GetBytes(Json.Write(message));
            var packet = new byte[5 + json.Length];
            WriteInt(packet, 0, json.Length + 1);
            packet[4] = JsonKind;
            Buffer.BlockCopy(json, 0, packet, 5, json.Length);
            Send(packet);
        }

        public void SendFrame(long id, string header, byte[] jpeg)
        {
            byte[] head = Encoding.UTF8.GetBytes(header);
            int length = 1 + 4 + 4 + head.Length + jpeg.Length;
            var packet = new byte[4 + length];
            WriteInt(packet, 0, length);
            packet[4] = FrameKind;
            WriteInt(packet, 5, (int)id);
            WriteInt(packet, 9, head.Length);
            Buffer.BlockCopy(head, 0, packet, 13, head.Length);
            Buffer.BlockCopy(jpeg, 0, packet, 13 + head.Length, jpeg.Length);
            Send(packet);
        }

        public void Close()
        {
            if (Interlocked.Exchange(ref closed, 1) == 1)
            {
                return;
            }
            server.Dropped(this);
            outbox.CompleteAdding();
            try
            {
                tcp.Close();
            }
            catch (Exception)
            {
            }
        }

        private void Send(byte[] packet)
        {
            if (Volatile.Read(ref closed) == 1)
            {
                return;
            }
            try
            {
                // A launcher that stops reading is gone: drop it rather than stall the game.
                if (!outbox.TryAdd(packet, 2000))
                {
                    Close();
                }
            }
            catch (InvalidOperationException)
            {
            }
        }

        private void ReadLoop()
        {
            try
            {
                var lengthBytes = new byte[4];
                while (Volatile.Read(ref closed) == 0)
                {
                    ReadExactly(lengthBytes, 4);
                    int length = BitConverter.ToInt32(lengthBytes, 0);
                    if (length < 1 || length > MaxMessage)
                    {
                        throw new IOException("Bad message size.");
                    }
                    var body = new byte[length];
                    ReadExactly(body, length);
                    if (body[0] != JsonKind)
                    {
                        continue;
                    }
                    if (!(Json.Parse(Encoding.UTF8.GetString(body, 1, length - 1)) is Dictionary<string, object> message))
                    {
                        continue;
                    }
                    var request = new Request
                    {
                        Client = this,
                        Id = Json.Long(message, "id"),
                        Cmd = Json.Str(message, "cmd"),
                        Args = (message.TryGetValue("args", out var args) ? args as Dictionary<string, object> : null)
                            ?? new Dictionary<string, object>(),
                    };
                    if (!greeted)
                    {
                        if (request.Cmd != "hello" || !SameText(Json.OptStr(request.Args, "token"), server.Token))
                        {
                            request.Fail("Wrong password.");
                            Thread.Sleep(200);
                            return;
                        }
                        greeted = true;
                        log.LogInfo("The launcher's live editor connected.");
                    }
                    if (request.Cmd.StartsWith("lua-debug", StringComparison.Ordinal))
                    {
                        // The Lua debugger answers from here: while a script is paused, the
                        // game's main thread (which runs the other commands) is waiting on it.
                        Commands.Debugger(request);
                        continue;
                    }
                    server.Requests.Enqueue(request);
                }
            }
            catch (Exception e)
            {
                if (Volatile.Read(ref closed) == 0)
                {
                    log.LogDebug("Live editor connection ended: " + e.Message);
                }
            }
            finally
            {
                Close();
            }
        }

        private void WriteLoop()
        {
            try
            {
                foreach (var packet in outbox.GetConsumingEnumerable())
                {
                    stream.Write(packet, 0, packet.Length);
                }
            }
            catch (Exception)
            {
                Close();
            }
        }

        private void ReadExactly(byte[] buffer, int count)
        {
            int read = 0;
            while (read < count)
            {
                int n = stream.Read(buffer, read, count - read);
                if (n <= 0)
                {
                    throw new IOException("Connection closed.");
                }
                read += n;
            }
        }

        private static void WriteInt(byte[] buffer, int at, int value)
        {
            buffer[at] = (byte)value;
            buffer[at + 1] = (byte)(value >> 8);
            buffer[at + 2] = (byte)(value >> 16);
            buffer[at + 3] = (byte)(value >> 24);
        }

        /// <summary>Compares in constant time, so the password can't be guessed by timing.</summary>
        private static bool SameText(string a, string b)
        {
            if (a == null || b == null || a.Length != b.Length)
            {
                return false;
            }
            int diff = 0;
            for (int i = 0; i < a.Length; i++)
            {
                diff |= a[i] ^ b[i];
            }
            return diff == 0;
        }
    }
}
