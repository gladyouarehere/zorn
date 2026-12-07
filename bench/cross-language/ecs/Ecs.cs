using System;
using System.Diagnostics;

static class Program
{
    const int Width = 256;
    const int Lanes = 4 * Width;

    readonly record struct Handle(int Index, uint Generation);
    struct Entity
    {
        public uint Id, X, Y, Velocity;

        public Entity(uint id)
        {
            Id = id;
            X = id * 3;
            Y = id * 5;
            Velocity = 1 + id % 31;
        }
    }

    sealed class Arena(int size)
    {
        readonly Entity[] slots = new Entity[size];
        public readonly uint[] Generations = new uint[size];
        public int High { get; private set; }
        int freeHead = -1;

        bool Live(Handle h) =>
            (uint)h.Index < (uint)High && (h.Generation & 1) != 0 &&
            Generations[h.Index] == h.Generation;

        public ref Entity At(Handle h)
        {
            if (!Live(h)) throw new InvalidOperationException("stale handle");
            return ref slots[h.Index];
        }

        public Handle Allocate(Entity entity)
        {
            int i = freeHead;
            if (i == -1) i = High++;
            else freeHead = unchecked((int)slots[i].Id);
            slots[i] = entity;
            return new Handle(i, ++Generations[i]);
        }

        public bool Release(Handle h)
        {
            if (!Live(h)) return false;
            if (++Generations[h.Index] != uint.MaxValue - 1)
            {
                slots[h.Index].Id = unchecked((uint)freeHead);
                freeHead = h.Index;
            }
            return true;
        }
    }

    struct Lane
    {
        public Handle Current, Retired;
    }

    sealed class World
    {
        readonly Arena arena;
        readonly Lane[] events = new Lane[Lanes];
        readonly int size;
        int tick;
        ulong accepted, rejected;

        public World(int size)
        {
            this.size = size;
            arena = new Arena(size);
            int stride = size / Lanes;
            for (int i = 0; i < size; i++)
            {
                Handle h = arena.Allocate(new Entity((uint)i));
                if (i < stride * Lanes && i % stride == 0) events[i / stride].Current = h;
            }
        }

        public void Step()
        {
            int bucket = tick % 4 * Width;
            if (tick != 0)
            {
                int previous = (bucket + 3 * Width) % Lanes;
                for (int i = previous; i < previous + Width; i++)
                {
                    arena.At(events[i].Current).Velocity += 7;
                    accepted++;
                }
            }
            Span<Lane> due = events.AsSpan(bucket, Width);
            foreach (ref readonly Lane lane in due)
            {
                if (lane.Retired.Generation != 0)
                {
                    if (arena.Release(lane.Retired)) throw new InvalidOperationException("stale release succeeded");
                    rejected++;
                }
            }
            foreach (ref Lane lane in due)
            {
                if (!arena.Release(lane.Current)) throw new InvalidOperationException("live release failed");
                lane.Retired = lane.Current;
            }
            for (int i = 0; i < due.Length; i++)
                due[i].Current = arena.Allocate(new Entity((uint)(size + tick * Width + i)));

            for (int i = 0; i < arena.High; i++)
            {
                uint gen = arena.Generations[i];
                if ((gen & 1) != 0)
                {
                    ref Entity e = ref arena.At(new Handle(i, gen));
                    e.X = unchecked(e.X + e.Velocity);
                    e.Y = unchecked(e.Y + e.X);
                }
            }
            tick++;
        }

        static ulong Mix(ulong hash, ulong value) => unchecked((hash ^ value) * 1099511628211UL);

        public ulong Checksum()
        {
            ulong hash = Mix(Mix(Mix(14695981039346656037UL, (ulong)tick), accepted), rejected);
            int count = 0;
            for (int i = 0; i < arena.High; i++)
            {
                uint gen = arena.Generations[i];
                if ((gen & 1) != 0)
                {
                    ref readonly Entity e = ref arena.At(new Handle(i, gen));
                    hash = Mix(Mix(Mix(Mix(hash, e.Id), e.X), e.Y), e.Velocity);
                    count++;
                }
            }
            if (count != size) throw new InvalidOperationException("incorrect live count");
            foreach (Lane lane in events) hash = Mix(hash, arena.At(lane.Current).Id);
            return hash;
        }
    }

    static void Main(string[] args)
    {
        if (args.Length != 3) throw new ArgumentException("expected ENTITIES WARMUP TICKS");
        World world = new(int.Parse(args[0]));
        int warmup = int.Parse(args[1]);
        long[] frames = new long[int.Parse(args[2])];
        double nsPerTick = 1e9 / Stopwatch.Frequency;
        for (int i = 0; i < warmup; i++) world.Step();
        for (int i = 0; i < frames.Length; i++)
        {
            long start = Stopwatch.GetTimestamp();
            world.Step();
            frames[i] = (long)((Stopwatch.GetTimestamp() - start) * nsPerTick);
        }
        Console.WriteLine($"{world.Checksum():x16}");
        foreach (long frame in frames) Console.WriteLine(frame);
    }
}
