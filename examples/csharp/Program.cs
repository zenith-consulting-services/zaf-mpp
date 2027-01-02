// Part of zaf-mpp (LGPL-2.1-or-later). Reads a schedule in batches, in C#.
//
//   cargo build --release
//   dotnet run --project examples/csharp -- target/release/libzaf_mpp.so schedule.xer
//
// (libzaf_mpp.dylib on macOS, zaf_mpp.dll on Windows.)

using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;

if (args.Length != 2)
{
    Console.Error.WriteLine("usage: schedule LIBRARY SCHEDULE");
    return 2;
}
Console.OutputEncoding = new UTF8Encoding(false);
var library = NativeLibrary.Load(Path.GetFullPath(args[0]));
NativeLibrary.SetDllImportResolver(Assembly.GetExecutingAssembly(), (_, _, _) => library);

var tasks = 0;
try
{
    foreach (var batch in Schedule.Read(File.ReadAllBytes(args[1])))
    {
        // Only the first batch has the properties.
        if (batch.Properties is { } properties)
            Console.WriteLine($"Project: {properties.Title ?? "(no name)"}");
        foreach (var task in batch.Tasks)
        {
            if (tasks++ < 5) Console.WriteLine($"{task.Id}: {task.Name ?? "(no name)"}");
        }
    }
}
catch (InvalidDataException e)
{
    Console.Error.WriteLine(e.Message);
    return 1;
}
Console.WriteLine($"Tasks: {tasks}");
return 0;

// The fields that this program uses; System.Text.Json ignores the others. With
// OmitEmpty a field that is null or an empty list is missing, and its property
// keeps the value it has here.
record Text(Batch? Ok, Error? Error);
record Error(string Kind, string Message);
record Properties(string? Title);
record ScheduleTask(int Id, string? Name);
class Batch
{
    public Properties? Properties { get; init; }
    public List<ScheduleTask> Tasks { get; init; } = [];
}

/// <summary>A stream of batches. Closed once, also if an exception is thrown.</summary>
sealed class ZafMppStream() : SafeHandle(0, ownsHandle: true)
{
    public override bool IsInvalid => handle == 0;

    protected override bool ReleaseHandle()
    {
        Native.zaf_mpp_stream_close(handle);
        return true;
    }
}

static class Schedule
{
    const uint OmitEmpty = 1;

    static readonly JsonSerializerOptions Json = new() { PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower };

    public static IEnumerable<Batch> Read(byte[] file)
    {
        if (Native.zaf_mpp_abi_version() != 2)
            throw new NotSupportedException("The library has another interface version.");
        using var stream = Native.zaf_mpp_stream_open(file, (nuint)file.Length, OmitEmpty);
        while (Next(stream) is { } text)
        {
            if (text.Error is { } error) throw new InvalidDataException($"{error.Kind}: {error.Message}");
            yield return text.Ok!;
        }
    }

    static Text? Next(ZafMppStream stream)
    {
        var text = Native.zaf_mpp_stream_next(stream);
        if (text == 0) return null;
        try
        {
            return JsonSerializer.Deserialize<Text>(Marshal.PtrToStringUTF8(text)!, Json);
        }
        finally
        {
            Native.zaf_mpp_free_string(text);
        }
    }
}

static class Native
{
    [DllImport("zaf_mpp")] public static extern uint zaf_mpp_abi_version();
    [DllImport("zaf_mpp")] public static extern ZafMppStream zaf_mpp_stream_open(byte[] bytes, nuint len, uint flags);
    [DllImport("zaf_mpp")] public static extern nint zaf_mpp_stream_next(ZafMppStream stream);
    [DllImport("zaf_mpp")] public static extern void zaf_mpp_stream_close(nint stream);
    [DllImport("zaf_mpp")] public static extern void zaf_mpp_free_string(nint text);
}
