using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Text.Json;
using FM.UI;
using HarmonyLib;
using SI.Bindable;
using SI.Bindable.Reference.Core;
using SI.Core;
using SI.Interop;

namespace FM27Trainer.Bridge;

/// <summary>
/// Araştırma, Aşama 1 (yalnızca log). FM'nin antrenmanla ilgili hangi kanalları hangi yol, property ve
/// bağlamla açtığını <c>bepinex-probe-log.jsonl</c> dosyasına yazar. Hiçbir şey göndermez veya ayarlamaz
/// (SendEvent, Set, Bind yok); yalnızca FM'nin zaten yaptığı çağrıları izler. Yalnızca FM açılırken
/// <c>bepinex-probe.flag</c> dosyası varsa yamalanır; yoksa bridge eskisi gibi çalışır.
/// </summary>
internal static class ProbePatches
{
    internal static readonly string FlagPath = Path.Combine(Plugin.OutDir, "bepinex-probe.flag");
    internal static readonly string LogPath = Path.Combine(Plugin.OutDir, "bepinex-probe-log.jsonl");

    private const int MaxLines = 5000;
    /// <summary>FM açılışında dosya bundan büyükse <c>.old</c> olarak döndürülür (tek eski kopya).</summary>
    private const long MaxBytes = 2L * 1024 * 1024;
    private static int _lines;
    private static bool _rotated;
    private static readonly object FileLock = new();
    // aynı (property, kaynak türü) için tek satır: dosya küçük kalsın
    private static readonly ConcurrentDictionary<string, byte> SeenOpen = new();
    private static readonly ConcurrentDictionary<string, byte> SeenContext = new();
    private static readonly ConcurrentDictionary<int, string> OpenKeys = new();

    internal static bool Enabled => File.Exists(FlagPath);

    /// <summary>FM açılırken işaret dosyası vardı ve probe yamalandı (Plugin.Load bir kez belirler).</summary>
    internal static bool Active;

    private static bool Interesting(string prop) =>
        prop.IndexOf("Training", StringComparison.OrdinalIgnoreCase) >= 0
        || prop.IndexOf("Intensity", StringComparison.OrdinalIgnoreCase) >= 0
        || prop.IndexOf("Focus", StringComparison.OrdinalIgnoreCase) >= 0
        || prop.IndexOf("Role", StringComparison.OrdinalIgnoreCase) >= 0
        || prop.IndexOf("Position", StringComparison.OrdinalIgnoreCase) >= 0;

    [HarmonyPatch(typeof(InteropDataHandler), nameof(InteropDataHandler.OpenChannel))]
    [HarmonyPostfix]
    private static void OnOpenChannel(InteropDataHandler __instance, TypedValue source, Bindings.Property property, Bindings.Key key)
    {
        try
        {
            var prop = property?.Name ?? "";
            if (!Interesting(prop)) return;
            var src = SourceName(source);
            var kind = src.Split(':')[0];
            OpenKeys[key.GetHashCode()] = prop;
            if (!SeenOpen.TryAdd($"{prop}|{kind}", 0)) return;
            Write(new Dictionary<string, object?>
            {
                ["ev"] = "open",
                ["property"] = prop,
                ["property_id"] = Safe(() => property!.ID.ToString()),
                ["path"] = PathOf(__instance, key),
                ["source"] = src,
                ["pairs"] = Pairs(source),
                ["contexts"] = Contexts(__instance, key),
                ["open_channels"] = OpenCount(__instance),
            });
        }
        catch (Exception ex)
        {
            Plugin.LogSource.LogDebug($"probe open err: {ex.Message}");
        }
    }

    [HarmonyPatch(typeof(InteropDataHandler), nameof(InteropDataHandler.CloseChannel))]
    [HarmonyPostfix]
    private static void OnCloseChannel(InteropDataHandler __instance, Bindings.Key key)
    {
        try
        {
            if (!OpenKeys.TryRemove(key.GetHashCode(), out var prop)) return;
            Write(new Dictionary<string, object?>
            {
                ["ev"] = "close",
                ["property"] = prop,
                ["open_channels"] = OpenCount(__instance),
            });
        }
        catch { }
    }

    [HarmonyPatch(typeof(InteropDataHandler), nameof(InteropDataHandler.CanHandle))]
    [HarmonyPostfix]
    private static void OnCanHandle(bool __result, TypedValue source, Bindings.Property property, Il2CppSystem.Collections.Generic.List<string> outRequiredContext)
    {
        try
        {
            var prop = property?.Name ?? "";
            if (!Interesting(prop) || outRequiredContext == null || outRequiredContext.Count == 0) return;
            var ctx = new List<string>();
            for (var i = 0; i < outRequiredContext.Count; i++)
                ctx.Add(outRequiredContext[i]);
            if (!SeenContext.TryAdd($"{prop}|{string.Join(",", ctx)}", 0)) return;
            Write(new Dictionary<string, object?>
            {
                ["ev"] = "can_handle",
                ["property"] = prop,
                ["result"] = __result,
                ["source"] = SourceName(source),
                ["required_context"] = ctx,
            });
        }
        catch { }
    }

    internal static string SourceName(TypedValue? source)
    {
        if (source == null || source.IsNull) return "";
        return Safe(() => source.Get()?.TryCast<InteropReference>()?.ID.ToString()) ?? "";
    }

    private static List<object>? Pairs(TypedValue? source)
    {
        try
        {
            var pairs = source?.Get()?.TryCast<InteropReference>()?.m_id;
            if (pairs == null) return null;
            var res = new List<object>();
            for (var i = 0; i < pairs.Count; i++)
                res.Add(new { id = pairs[i].ID, value = pairs[i].Value });
            return res;
        }
        catch
        {
            return null;
        }
    }

    private static string? PathOf(InteropDataHandler handler, Bindings.Key key)
    {
        try
        {
            var bindings = handler.BindingTree?.m_bindings;
            if (bindings == null) return null;
            var k = key;
            return bindings.GetPathDebug(ref k);
        }
        catch (Exception ex)
        {
            return $"<{ex.GetType().Name}: {ex.Message}>";
        }
    }

    // Aşama 1b: FM'nin bu kanal için bağlamı (Judge, team, human, Person) ağacın hangi düğümünde bulduğu
    // ve o düğümde ne durduğu. Yalnızca arama ve okuma: FindContext, GetPathDebug, Get.
    private static readonly string[] ContextNames = { "Judge", "team", "human", "Person" };

    private static object? Contexts(InteropDataHandler handler, Bindings.Key key)
    {
        try
        {
            // `is null`: HandlerAccess bir record; `==` FM'nin kendi op_Equality'sini çağırır
            var access = handler.BindingTree;
            if (access is null) return "<no BindingTree>";
            var bindings = access.m_bindings;
            if (bindings is null) return "<no bindings>";
            var res = new Dictionary<string, object?>();
            foreach (var name in ContextNames)
            {
                try
                {
                    var k = key;
                    var span = Il2CppSystem.MemoryExtensions.AsSpan(name);
                    var ctxKey = access.FindContext(ref k, ref span);
                    if (!ctxKey.IsValid())
                    {
                        res[name] = null;
                        continue;
                    }
                    var ck = ctxKey;
                    var value = access.Get(ref ck);
                    res[name] = new Dictionary<string, object?>
                    {
                        ["path"] = Safe(() => { var p = ctxKey; return bindings.GetPathDebug(ref p); }),
                        ["source"] = SourceName(value),
                        ["pairs"] = Pairs(value),
                        ["text"] = value is null || value.IsNull ? null : Safe(() => value.AsString()),
                    };
                }
                catch (Exception ex)
                {
                    res[name] = $"<{ex.GetType().Name}: {ex.Message}>";
                }
            }
            return res;
        }
        catch (Exception ex)
        {
            return $"<{ex.GetType().Name}: {ex.Message}>";
        }
    }

    internal static int? OpenCount(InteropDataHandler handler)
    {
        try { return handler.m_channels?.m_open?.Count; }
        catch { return null; }
    }

    private static string? Safe(Func<string?> f)
    {
        try { return f(); }
        catch { return null; }
    }

    internal static void Write(Dictionary<string, object?> row)
    {
        lock (FileLock)
        {
            if (_lines >= MaxLines) return;
            if (!_rotated)
            {
                _rotated = true;
                try
                {
                    var info = new FileInfo(LogPath);
                    if (info.Exists && info.Length > MaxBytes)
                        File.Move(LogPath, LogPath + ".old", true);
                }
                catch { }
            }
            _lines++;
            row["utc"] = System.DateTime.UtcNow.ToString("O");
            try { File.AppendAllText(LogPath, JsonSerializer.Serialize(row) + Environment.NewLine); }
            catch { }
        }
    }
}
