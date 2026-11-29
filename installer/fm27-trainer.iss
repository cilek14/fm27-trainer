; FM27 Training Assistant — Windows kurulum programı (Inno Setup 6).
; Tasarım: docs/superpowers/specs/2026-11-29-installer-wizard-design.md
;
;   iscc /DAppVersion=1.5.1 /DSourceExe="..\dist\FM27 Training Assistant.exe" /O..\dist installer\fm27-trainer.iss
;
; Uygulamayı yönetici izni olmadan kullanıcı klasörüne kurar (güncelleyici exe'yi yerinde değiştirebilsin),
; kısayol oluşturur ve uygulamayı --setup ile açar. Bridge DLL'ini uygulama kendisi kurar (exe'ye gömülü);
; kaldırma onu FM27 klasöründen silmez.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef SourceExe
  #define SourceExe "..\dist\FM27 Training Assistant.exe"
#endif

[Setup]
AppId={{D51D4266-695E-4C0C-8C82-905AF83128B2}
AppName=FM27 Training Assistant
AppVersion={#AppVersion}
AppPublisher=cilek14
AppPublisherURL=https://github.com/cilek14/fm27-trainer
DefaultDirName={localappdata}\Programs\FM27 Training Assistant
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputBaseFilename=FM27-Training-Assistant-Setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
UninstallDisplayIcon={app}\FM27 Training Assistant.exe
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "turkish"; MessagesFile: "compiler:Languages\Turkish.isl"

[Messages]
english.ConfirmUninstall=Are you sure you want to completely remove %1?%n%nThe FM27 game plugin (bridge) in your FM27 folder is not removed.
turkish.ConfirmUninstall=%1 ve tüm bileşenleri kaldırılsın mı?%n%nFM27 klasörünüzdeki oyun eklentisi (köprü) kaldırılmaz.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "FM27 Training Assistant.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\FM27 Training Assistant"; Filename: "{app}\FM27 Training Assistant.exe"
Name: "{autodesktop}\FM27 Training Assistant"; Filename: "{app}\FM27 Training Assistant.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\FM27 Training Assistant.exe"; Parameters: "--setup"; Description: "{cm:LaunchProgram,FM27 Training Assistant}"; Flags: nowait postinstall skipifsilent
