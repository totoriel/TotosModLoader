using System;
using System.IO;
using System.Text;

namespace TotosModLoader.Scripting
{
    /// <summary>A script's printed text (Lua's io.write, Python's print): to the log, a line at a time.</summary>
    internal sealed class LineWriter : Stream
    {
        private readonly Action<string> line;
        private readonly StringBuilder pending = new StringBuilder();

        public LineWriter(Action<string> line) => this.line = line;

        public override void Write(byte[] buffer, int offset, int count)
        {
            pending.Append(Encoding.UTF8.GetString(buffer, offset, count));
            string text = pending.ToString();
            int end;
            while ((end = text.IndexOf('\n')) >= 0)
            {
                line(text.Substring(0, end).TrimEnd('\r'));
                text = text.Substring(end + 1);
            }
            pending.Clear().Append(text);
        }

        public override void Flush()
        {
            if (pending.Length > 0)
            {
                line(pending.ToString());
                pending.Clear();
            }
        }

        public override bool CanRead => false;

        public override bool CanSeek => false;

        public override bool CanWrite => true;

        public override long Length => 0;

        public override long Position { get => 0; set { } }

        public override int Read(byte[] buffer, int offset, int count) => throw new NotSupportedException();

        public override long Seek(long offset, SeekOrigin origin) => throw new NotSupportedException();

        public override void SetLength(long value) => throw new NotSupportedException();
    }
}
