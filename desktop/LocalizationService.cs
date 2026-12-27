using System.ComponentModel;
using System.Globalization;
using System.IO;
using System.Reflection;
using System.Text.Json;

namespace VelZipGUI;

public sealed record LanguageOption(string Code, string NativeName);

public sealed class LocalizationService : INotifyPropertyChanged
{
    public static LocalizationService Current { get; } = new();

    public static readonly IReadOnlyList<LanguageOption> SupportedLanguages = new LanguageOption[]
    {
        new("en", "English"),
        new("tr", "Türkçe"),
        new("de", "Deutsch"),
        new("es", "Español"),
        new("fr", "Français"),
        new("zh-CN", "中文 (简体)"),
        new("ja", "日本語"),
        new("ru", "Русский"),
    };

    private Dictionary<string, string> _fallback = new(StringComparer.Ordinal);
    private Dictionary<string, string> _active = new(StringComparer.Ordinal);
    private AppSettings _settings = new();

    public string SelectedSetting { get; private set; } = "auto";

    public event PropertyChangedEventHandler? PropertyChanged;
    public event EventHandler? LanguageChanged;

    public string this[string key]
    {
        get
        {
            if (_active.TryGetValue(key, out string? val) && !string.IsNullOrEmpty(val))
                return val;
            if (_fallback.TryGetValue(key, out string? fb) && !string.IsNullOrEmpty(fb))
                return fb;
            return key;
        }
    }

    public void Initialize()
    {
        _fallback = LoadLocaleDictionary("en");
        _settings = AppSettings.Load();
        ApplyLanguage(_settings.Language, persist: false);
    }

    public void SetLanguage(string codeOrAuto)
    {
        ApplyLanguage(codeOrAuto, persist: true);
    }

    private void ApplyLanguage(string codeOrAuto, bool persist)
    {
        SelectedSetting = string.IsNullOrWhiteSpace(codeOrAuto) ? "auto" : codeOrAuto;
        string resolved = SelectedSetting.Equals("auto", StringComparison.OrdinalIgnoreCase)
            ? ResolveSystemCulture()
            : NormalizeCode(SelectedSetting);

        _active = resolved == "en" ? _fallback : LoadLocaleDictionary(resolved);

        if (persist)
        {
            _settings = AppSettings.Load();
            _settings.Language = SelectedSetting;
            _settings.Save();
        }

        PropertyChanged?.Invoke(this, new PropertyChangedEventArgs("Item[]"));
        LanguageChanged?.Invoke(this, EventArgs.Empty);
    }

    private static string ResolveSystemCulture()
    {
        var ui = CultureInfo.CurrentUICulture;
        string full = ui.Name;
        foreach (var opt in SupportedLanguages)
        {
            if (opt.Code.Equals(full, StringComparison.OrdinalIgnoreCase))
                return opt.Code;
        }
        if (full.StartsWith("zh", StringComparison.OrdinalIgnoreCase))
            return "zh-CN";
        string two = ui.TwoLetterISOLanguageName;
        foreach (var opt in SupportedLanguages)
        {
            if (opt.Code.Equals(two, StringComparison.OrdinalIgnoreCase))
                return opt.Code;
        }
        return "en";
    }

    private static string NormalizeCode(string code)
    {
        foreach (var opt in SupportedLanguages)
        {
            if (opt.Code.Equals(code, StringComparison.OrdinalIgnoreCase))
                return opt.Code;
        }
        return "en";
    }

    private static Dictionary<string, string> LoadLocaleDictionary(string code)
    {
        var asm = Assembly.GetExecutingAssembly();
        string suffix = $".Locales.{code}.json";
        string? resName = asm.GetManifestResourceNames()
            .FirstOrDefault(n => n.EndsWith(suffix, StringComparison.OrdinalIgnoreCase));
        if (resName == null)
            return new Dictionary<string, string>(StringComparer.Ordinal);

        using Stream? stream = asm.GetManifestResourceStream(resName);
        if (stream == null)
            return new Dictionary<string, string>(StringComparer.Ordinal);

        return JsonSerializer.Deserialize<Dictionary<string, string>>(stream)
            ?? new Dictionary<string, string>(StringComparer.Ordinal);
    }

    public static string T(string key) => Current[key];

    public static string F(string key, params object[] args)
    {
        string fmt = Current[key];
        try
        {
            return string.Format(CultureInfo.CurrentCulture, fmt, args);
        }
        catch
        {
            return fmt;
        }
    }
}
