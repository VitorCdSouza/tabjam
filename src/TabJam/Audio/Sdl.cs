using System.Runtime.InteropServices;

namespace TabJam.Audio;

// the few SDL3 audio calls the app needs. SDL3 talks to PipeWire natively, which gives every
// input of the pedalboard by name and a small device buffer.
internal static unsafe partial class Sdl
{
    private const string Lib = "libSDL3.so.0";

    public const uint InitAudio = 0x10;
    public const uint DefaultPlayback = 0xFFFFFFFF;
    public const uint DefaultRecording = 0xFFFFFFFE;
    public const int AudioF32 = 0x8120;

    [StructLayout(LayoutKind.Sequential)]
    public struct AudioSpec
    {
        public int Format;
        public int Channels;
        public int Freq;
    }

    [LibraryImport(Lib, EntryPoint = "SDL_InitSubSystem")]
    [return: MarshalAs(UnmanagedType.U1)]
    public static partial bool InitSubSystem(uint flags);

    [LibraryImport(Lib, EntryPoint = "SDL_SetHint", StringMarshalling = StringMarshalling.Utf8)]
    [return: MarshalAs(UnmanagedType.U1)]
    public static partial bool SetHint(string name, string value);

    [LibraryImport(Lib, EntryPoint = "SDL_GetError")]
    private static partial nint GetErrorPtr();

    public static string Error => Marshal.PtrToStringUTF8(GetErrorPtr()) ?? "";

    [LibraryImport(Lib, EntryPoint = "SDL_free")]
    public static partial void Free(void* mem);

    [LibraryImport(Lib, EntryPoint = "SDL_GetAudioRecordingDevices")]
    public static partial uint* GetAudioRecordingDevices(out int count);

    [LibraryImport(Lib, EntryPoint = "SDL_GetAudioDeviceName")]
    private static partial nint GetAudioDeviceNamePtr(uint device);

    public static string DeviceName(uint device) => Marshal.PtrToStringUTF8(GetAudioDeviceNamePtr(device)) ?? "";

    [LibraryImport(Lib, EntryPoint = "SDL_GetAudioDeviceFormat")]
    [return: MarshalAs(UnmanagedType.U1)]
    public static partial bool GetAudioDeviceFormat(uint device, out AudioSpec spec, out int sampleFrames);

    [LibraryImport(Lib, EntryPoint = "SDL_OpenAudioDeviceStream")]
    public static partial nint OpenAudioDeviceStream(uint device, AudioSpec* spec,
        delegate* unmanaged<nint, nint, int, int, void> callback, nint userdata);

    [LibraryImport(Lib, EntryPoint = "SDL_ResumeAudioStreamDevice")]
    [return: MarshalAs(UnmanagedType.U1)]
    public static partial bool ResumeAudioStreamDevice(nint stream);

    [LibraryImport(Lib, EntryPoint = "SDL_PauseAudioStreamDevice")]
    [return: MarshalAs(UnmanagedType.U1)]
    public static partial bool PauseAudioStreamDevice(nint stream);

    [LibraryImport(Lib, EntryPoint = "SDL_PutAudioStreamData")]
    [return: MarshalAs(UnmanagedType.U1)]
    public static partial bool PutAudioStreamData(nint stream, void* buffer, int length);

    [LibraryImport(Lib, EntryPoint = "SDL_GetAudioStreamData")]
    public static partial int GetAudioStreamData(nint stream, void* buffer, int length);

    [LibraryImport(Lib, EntryPoint = "SDL_DestroyAudioStream")]
    public static partial void DestroyAudioStream(nint stream);

    private static bool _ready;

    // safe to call from any thread before opening a stream.
    public static void EnsureAudio()
    {
        lock (typeof(Sdl))
        {
            if (_ready) return;
            SetHint("SDL_APP_NAME", "TabJam");
            // 256 frames is ~6 ms at 44.1 kHz: low enough to play along, high enough not to crackle.
            SetHint("SDL_AUDIO_DEVICE_SAMPLE_FRAMES", "256");
            if (!InitSubSystem(InitAudio)) throw new InvalidOperationException("SDL audio: " + Error);
            _ready = true;
        }
    }

    public static IReadOnlyList<(uint Id, string Name)> RecordingDevices()
    {
        EnsureAudio();
        var list = GetAudioRecordingDevices(out var count);
        if (list == null) return [];
        try
        {
            var result = new List<(uint, string)>(count);
            for (var i = 0; i < count; i++) result.Add((list[i], DeviceName(list[i])));
            return result;
        }
        finally
        {
            Free(list);
        }
    }
}
