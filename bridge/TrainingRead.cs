using System;
using System.Collections.Generic;
using System.IO;
using System.Text.Json;
using FM.GamePlugin;
using FM.UI;
using HarmonyLib;
using SI.Bindable;
using SI.Core;
using SI.Interop;

namespace FM27Trainer.Bridge;

/// <summary>
/// Bireysel antrenman ekranını açmadan oyuncuların yoğunluk, pozisyon/rol, Additional Focus ve OOP rolü
/// antrenmanını okur (yalnızca okuma; SendEvent yok, oyun verisine dokunmaz).
///
/// Uygulama <c>bepinex-read-cmd.json</c> ({"runtime_ids":[...], "properties"?, "judge_runtime_id"?}) yazar.
/// Bridge FM'nin arayüz bağlama ağacına kendi geçici dalını açar (<c>FM27TrainerRead</c>,
/// NodeFlags.Temporary): <c>Team</c> = kökteki <c>Human.Team</c>, <c>judge</c> = kökteki <c>Human</c>
/// (menajer; Additional Focus ve OOP rolü bu bağlamı ister), <c>p&lt;id&gt;</c> = oyuncunun
/// PlayerTrainingReference'ı. Her property'ye BindOneShot ile bağlanır; kanalı FM açar, değer
/// <see cref="InteropChannelPatches"/>'in yakalama koduyla dump'a düşer. Oyuncu düğümü 4 sn sonra, dalın
/// kalanı iş bitince silinir. Sonuç <c>bepinex-read-result.json</c>'a yazılır.
/// Ölçüm: 29 Kas 2026, Steam 26797085 Windows, 25 oyuncu × 4 property, 9 sn, 100/100 değer.
/// </summary>
internal static class TrainingReadPatches
{
    internal static readonly string ReadCmdPath = Path.Combine(Plugin.OutDir, "bepinex-read-cmd.json");
    internal static readonly string ReadResultPath = Path.Combine(Plugin.OutDir, "bepinex-read-result.json");

    /// <summary>FM'nin interop işleyicisi (ilk açılan kanaldan); bağlama ağacı buradan alınır.</summary>
    internal static InteropDataHandler? Handler;

    private const string Root = "FM27TrainerRead";
    private static readonly string[] DefaultProps = { "TrainingIntensityOrRest", "TrainingPosition", "AdditionalFocus", "OOPTraining" };
    private const int PlayersPerTick = 3;
    private const int MaxPlayers = 200;
    private const long RemoveAfterMs = 4000;
    private const long PollMs = 500;
    private const int PersonTag = 0x01000000;

    private sealed class ReadCmd
    {
        public List<uint>? runtime_ids { get; set; }
        public List<string>? properties { get; set; }
        /// <summary>Judge bağlamı: yoksa ya da 0 ise kökteki Human (menajer); başka bir sayı = o kişinin
        /// PersonReference'ı. Judge olmadan FM Additional Focus ve OOP rolü için kanal açmıyor.</summary>
        public uint? judge_runtime_id { get; set; }
        /// <summary>Takımın Taktiksel Verimlilik'ini de oku (FM'de ekran açmadan): TeamTacticReference
        /// (tür 126, oturum, 1651271022 = 1, takım) → TacticalEffectiveness. Değer mevcut yakalama koduyla
        /// dump'ın "data" kısmına düşer.</summary>
        public bool? tactical_effectiveness { get; set; }
    }

    private sealed record Pending(uint Id, Bindings.Key Node, long StartedMs);

    private static readonly Queue<uint> Queue = new();
    private static readonly List<Pending> InFlight = new();
    // Il2Cpp tarafına verilen geri çağrılar ve sahip nesne: GC toplamasın diye burada tutulur
    private static readonly List<object> KeepAlive = new();
    private static Il2CppSystem.Object? _owner;
    private static Bindings.Key? _teamNode;
    private static Bindings.Key? _judgeNode;
    private static bool _wantTactic;
    private static bool _tacticBound;
    private const uint PairTeamRef = 1685218662u;
    private const uint PairTacticFlag = 1651271022u;
    private static string[] _props = DefaultProps;
    private static uint _judgeId;
    private static long _lastPollMs;
    private static int _players;
    private static int _values;
    private static string? _error;

    [HarmonyPatch(typeof(GameInteropSubsystem), nameof(GameInteropSubsystem.Tick))]
    [HarmonyPostfix]
    private static void OnTick()
    {
        var now = Environment.TickCount64;
        if (now - _lastPollMs < PollMs) return;
        _lastPollMs = now;
        Bindings? bindings = null;
        try
        {
            TakeCommand();
            if (Queue.Count == 0 && InFlight.Count == 0) return;
            bindings = Handler?.BindingTree?.m_bindings;
            if (bindings is null) return; // FM henüz kanal açmadı: sonra yeniden dene
            if (InteropChannelPatches._managerRefVal == 0) return;

            RemoveFinished(bindings, now, force: false);
            for (var i = 0; i < PlayersPerTick && Queue.Count > 0; i++)
                Start(bindings, Queue.Dequeue(), now);
            if (Queue.Count == 0 && InFlight.Count == 0)
                Finish(bindings);
        }
        catch (Exception ex)
        {
            _error = $"{ex.GetType().Name}: {ex.Message}";
            Plugin.LogSource.LogWarning($"Training read err: {_error}");
            Log("error", new() { ["message"] = _error });
            // yarım kalan okumayı bırak ve geçici dalı temizle
            Queue.Clear();
            try
            {
                if (bindings is not null)
                {
                    RemoveFinished(bindings, now, force: true);
                    Finish(bindings);
                }
            }
            catch { }
        }
    }

    private static void TakeCommand()
    {
        if (!File.Exists(ReadCmdPath)) return;
        var raw = File.ReadAllText(ReadCmdPath);
        try { File.Delete(ReadCmdPath); } catch { }
        if (Queue.Count > 0 || InFlight.Count > 0)
        {
            Log("busy", new());
            return; // önceki okuma sürüyor; uygulama sonra yeniden ister
        }
        var cmd = JsonSerializer.Deserialize<ReadCmd>(raw);
        var ids = new HashSet<uint>();
        foreach (var id in cmd?.runtime_ids ?? new List<uint>())
            if (id != 0 && ids.Count < MaxPlayers && ids.Add(id)) Queue.Enqueue(id);
        _props = cmd?.properties is { Count: > 0 } ps ? ps.ToArray() : DefaultProps;
        _judgeId = cmd?.judge_runtime_id ?? 0;
        _wantTactic = cmd?.tactical_effectiveness == true;
        _tacticBound = false;
        // yalnızca Taktiksel Verimlilik isteniyorsa da (oyuncu yok) bir tur çalışsın
        if (ids.Count == 0 && _wantTactic)
            Queue.Enqueue(0);
        _players = ids.Count;
        _values = 0;
        _error = null;
        Log("read_start", new() { ["players"] = ids.Count, ["properties"] = _props, ["judge_runtime_id"] = _judgeId });
    }

    private static void EnsureContext(Bindings bindings)
    {
        if (!_teamNode.HasValue)
        {
            var team = bindings.Get(Il2CppSystem.MemoryExtensions.AsSpan("Human.Team"));
            Log("team", new() { ["source"] = ProbePatches.SourceName(team) });
            if (team is null || team.IsNull) throw new InvalidOperationException("Human.Team boş");
            var path = Il2CppSystem.MemoryExtensions.AsSpan($"{Root}.Team");
            _teamNode = bindings.Set(ref path, team, Bindings.NodeFlags.Temporary, Bindings.SetFlags.Default);
        }
        if (!_judgeNode.HasValue)
        {
            TypedValue judge;
            if (_judgeId == 0)
            {
                judge = bindings.Get(Il2CppSystem.MemoryExtensions.AsSpan("Human"));
            }
            else
            {
                var pairs = new Il2CppSystem.Collections.Generic.List<InteropReference.Pair>();
                pairs.Add(new InteropReference.Pair(825307168u, 28)); // referans türü: kişi
                if (InteropChannelPatches._sessionId != 0)
                    pairs.Add(new InteropReference.Pair(1198877028u, InteropChannelPatches._sessionId));
                pairs.Add(new InteropReference.Pair(1685218662u, PersonTag | (int)_judgeId));
                judge = TypedValue.Create(new PersonReference(pairs));
            }
            Log("judge", new() { ["runtime_id"] = _judgeId, ["source"] = ProbePatches.SourceName(judge) });
            if (judge is null || judge.IsNull) throw new InvalidOperationException("judge boş");
            var path = Il2CppSystem.MemoryExtensions.AsSpan($"{Root}.judge");
            _judgeNode = bindings.Set(ref path, judge, Bindings.NodeFlags.Temporary, Bindings.SetFlags.Default);
        }
    }

    private static void Start(Bindings bindings, uint id, long now)
    {
        EnsureContext(bindings);
        _owner ??= new Il2CppSystem.Object();
        if (_wantTactic && !_tacticBound)
        {
            _tacticBound = true;
            BindTactic(bindings, now);
        }
        if (id == 0) return; // yalnızca Taktiksel Verimlilik turu

        // FM işleyiciyi kaynağın tipine göre seçer: düz InteropReference değil, PlayerTrainingReference
        var pairs = InteropChannelPatches.BuildPlayerTargetRef(InteropChannelPatches._managerRefVal, id).m_id;
        var nodePath = Il2CppSystem.MemoryExtensions.AsSpan($"{Root}.p{id}");
        var node = bindings.Set(ref nodePath, TypedValue.Create(new PlayerTrainingReference(pairs)), Bindings.NodeFlags.Temporary, Bindings.SetFlags.Default);
        InFlight.Add(new Pending(id, node, now));

        foreach (var prop in _props)
        {
            var p = prop;
            // değerin kendisi bridge'in yakalama koduyla dump'a gider; burada yalnızca sayılır (her okumada
            // 4 × oyuncu satırı loglamak probe log'unu her 90 sn'de büyütüyordu)
            Action<Bindings.Key, TypedValue> onValue = (_, _) => _values++;
            Bindings.ValueChangedCallback cb = onValue;
            KeepAlive.Add(onValue);
            KeepAlive.Add(cb);
            var bindPath = Il2CppSystem.MemoryExtensions.AsSpan($"{Root}.p{id}.{p}");
            var key = bindings.BindOneShot(ref bindPath, _owner, cb);
            if (!key.IsValid())
                Log("bind_invalid", new() { ["runtime_id"] = id, ["property"] = p });
        }
    }

    /// <summary>Takımın taktik referansını (FM'nin kendi ekranındakiyle aynı çiftler) geçici dala koyup
    /// TacticalEffectiveness'e bağlanır. Takım referansı kökteki Human.Team'den alınır.</summary>
    private static void BindTactic(Bindings bindings, long now)
    {
        var team = bindings.Get(Il2CppSystem.MemoryExtensions.AsSpan("Human.Team"));
        var teamPairs = team?.Get()?.TryCast<InteropReference>()?.m_id;
        var teamVal = 0;
        if (teamPairs != null)
            for (var i = 0; i < teamPairs.Count; i++)
                if (teamPairs[i].ID == PairTeamRef) teamVal = teamPairs[i].Value;
        if (teamVal == 0)
        {
            Log("tactic_skip", new() { ["reason"] = "Human.Team referansında takım yok" });
            return;
        }
        var pairs = new Il2CppSystem.Collections.Generic.List<InteropReference.Pair>();
        pairs.Add(new InteropReference.Pair(825307168u, 126)); // referans türü: takım taktiği
        if (InteropChannelPatches._sessionId != 0)
            pairs.Add(new InteropReference.Pair(1198877028u, InteropChannelPatches._sessionId));
        pairs.Add(new InteropReference.Pair(PairTacticFlag, 1));
        pairs.Add(new InteropReference.Pair(PairTeamRef, teamVal));
        var path = Il2CppSystem.MemoryExtensions.AsSpan($"{Root}.tactic");
        var node = bindings.Set(ref path, TypedValue.Create(new TeamTacticReference(pairs)), Bindings.NodeFlags.Temporary, Bindings.SetFlags.Default);
        InFlight.Add(new Pending(0, node, now));

        Action<Bindings.Key, TypedValue> onValue = (_, _) => _values++;
        Bindings.ValueChangedCallback cb = onValue;
        KeepAlive.Add(onValue);
        KeepAlive.Add(cb);
        var bindPath = Il2CppSystem.MemoryExtensions.AsSpan($"{Root}.tactic.TacticalEffectiveness");
        var key = bindings.BindOneShot(ref bindPath, _owner, cb);
        Log("tactic_bind", new() { ["team"] = teamVal, ["valid"] = key.IsValid() });
    }

    private static void RemoveFinished(Bindings bindings, long now, bool force)
    {
        for (var i = InFlight.Count - 1; i >= 0; i--)
        {
            var pending = InFlight[i];
            if (!force && now - pending.StartedMs < RemoveAfterMs) continue;
            var node = pending.Node;
            InFlight.RemoveAt(i);
            bindings.Remove(ref node);
        }
    }

    private static void Finish(Bindings bindings)
    {
        if (_teamNode.HasValue)
        {
            var team = _teamNode.Value;
            _teamNode = null;
            bindings.Remove(ref team);
        }
        if (_judgeNode.HasValue)
        {
            var judge = _judgeNode.Value;
            _judgeNode = null;
            bindings.Remove(ref judge);
        }
        KeepAlive.Clear();
        Log("read_done", new() { ["players"] = _players, ["values"] = _values });
        WriteResult();
    }

    private static void WriteResult()
    {
        try
        {
            var res = new Dictionary<string, object?>
            {
                ["updated_utc"] = System.DateTime.UtcNow.ToString("O"),
                ["players"] = _players,
                ["properties"] = _props,
                ["values"] = _values,
                ["error"] = _error,
            };
            var tmp = ReadResultPath + ".tmp";
            File.WriteAllText(tmp, JsonSerializer.Serialize(res));
            File.Move(tmp, ReadResultPath, true);
        }
        catch { }
    }

    private static void Log(string ev, Dictionary<string, object?> row)
    {
        if (!ProbePatches.Active) return;
        row["ev"] = ev;
        var h = Handler;
        if (h is not null) row["open_channels"] = ProbePatches.OpenCount(h);
        ProbePatches.Write(row);
    }
}
