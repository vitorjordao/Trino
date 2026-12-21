using System;
using System.Collections.Generic;
using System.IO;
using System.Security.Cryptography;
using System.Text;

namespace Trino.UnityExport
{
    internal enum TuxbKind : ushort
    {
        Mesh = 1,
        ClipSamples = 2,
    }

    internal enum TuxbElementType : byte
    {
        U8 = 1,
        U16 = 2,
        U32 = 3,
        I32 = 4,
        F32 = 5,
    }

    internal sealed class TuxbStream
    {
        public readonly string Tag; // 4 ASCII bytes
        public readonly TuxbElementType ElementType;
        public readonly byte Components;
        public readonly ushort Index;
        public readonly uint ElementCount;
        public readonly byte[] Data;

        public TuxbStream(string tag, TuxbElementType elemType, byte components, ushort index, uint elementCount, byte[] data)
        {
            if (tag == null || tag.Length != 4)
                throw new ArgumentException($"TUXB tag must be 4 ASCII chars, got '{tag}'");
            Tag = tag;
            ElementType = elemType;
            Components = components;
            Index = index;
            ElementCount = elementCount;
            Data = data;
        }

        public static int SizeOf(TuxbElementType t)
        {
            switch (t)
            {
                case TuxbElementType.U8: return 1;
                case TuxbElementType.U16: return 2;
                case TuxbElementType.U32: return 4;
                case TuxbElementType.I32: return 4;
                case TuxbElementType.F32: return 4;
                default: throw new ArgumentOutOfRangeException(nameof(t));
            }
        }
    }

    internal struct BinRecord
    {
        public string Hash;
        public string Kind;
        public ulong Bytes;
    }

    /// <summary>
    /// Writes content-addressed .tuxb binary containers per docs/unity/EXPORT_FORMAT.md §3.2.
    /// </summary>
    internal sealed class TuxbStore
    {
        private readonly string _binDir;
        private readonly Dictionary<string, BinRecord> _records = new Dictionary<string, BinRecord>(StringComparer.Ordinal);

        public TuxbStore(string exportRoot)
        {
            _binDir = Path.Combine(exportRoot, "bin");
        }

        public IEnumerable<BinRecord> Records => _records.Values;
        public int Count => _records.Count;

        public string Write(TuxbKind kind, List<TuxbStream> rawStreams)
        {
            // Filter out empty streams (spec §3.2: "A stream with no elements is not written.")
            var streams = new List<TuxbStream>(rawStreams.Count);
            for (int i = 0; i < rawStreams.Count; i++)
            {
                if (rawStreams[i].ElementCount > 0)
                {
                    streams.Add(rawStreams[i]);
                }
            }

            uint streamCount = (uint)streams.Count;
            uint firstDataOffset = 32u + 32u * streamCount;

            // Compute offsets (each multiple of 8) and total file length (multiple of 8).
            var offsets = new ulong[streams.Count];
            ulong cursor = firstDataOffset;
            for (int i = 0; i < streams.Count; i++)
            {
                cursor = Align8(cursor);
                offsets[i] = cursor;
                ulong expectedLen = (ulong)streams[i].ElementCount * streams[i].Components * (ulong)TuxbStream.SizeOf(streams[i].ElementType);
                if ((ulong)streams[i].Data.Length != expectedLen)
                {
                    throw new InvalidOperationException(
                        $"TUXB stream '{streams[i].Tag}' data length {streams[i].Data.Length} != expected {expectedLen}");
                }
                cursor += expectedLen;
            }
            ulong totalLen = Align8(cursor);

            byte[] buffer = new byte[totalLen];
            using (var ms = new MemoryStream(buffer, true))
            using (var bw = new BinaryWriter(ms, Encoding.ASCII, true))
            {
                // Header (32 bytes)
                bw.Write((byte)'T');
                bw.Write((byte)'U');
                bw.Write((byte)'X');
                bw.Write((byte)'B');
                bw.Write((ushort)1); // version = 1
                bw.Write((ushort)kind);
                bw.Write(streamCount);
                bw.Write(firstDataOffset);
                bw.Write(totalLen);
                bw.Write((ulong)0); // reserved zero

                // Stream entries (32 bytes each)
                for (int i = 0; i < streams.Count; i++)
                {
                    var s = streams[i];
                    for (int c = 0; c < 4; c++)
                    {
                        bw.Write((byte)s.Tag[c]);
                    }
                    bw.Write((byte)s.ElementType);
                    bw.Write(s.Components);
                    bw.Write(s.Index);
                    bw.Write(s.ElementCount);
                    bw.Write((uint)0); // zero
                    bw.Write(offsets[i]);
                    bw.Write((ulong)s.Data.Length);
                }

                // Stream payloads
                for (int i = 0; i < streams.Count; i++)
                {
                    ms.Position = (long)offsets[i];
                    bw.Write(streams[i].Data);
                }
            }

            string hash = Sha256Prefix32(buffer);
            if (!_records.ContainsKey(hash))
            {
                Directory.CreateDirectory(_binDir);
                string filePath = Path.Combine(_binDir, hash + ".tuxb");
                File.WriteAllBytes(filePath, buffer);
                _records[hash] = new BinRecord
                {
                    Hash = hash,
                    Kind = kind == TuxbKind.Mesh ? "mesh" : "clip",
                    Bytes = totalLen,
                };
            }
            return hash;
        }

        private static ulong Align8(ulong v) => (v + 7ul) & ~7ul;

        private static string Sha256Prefix32(byte[] data)
        {
            using (var sha = SHA256.Create())
            {
                byte[] digest = sha.ComputeHash(data);
                var sb = new StringBuilder(32);
                for (int i = 0; i < 16; i++)
                {
                    sb.Append(digest[i].ToString("x2"));
                }
                return sb.ToString();
            }
        }
    }
}
