<#
.SYNOPSIS
Antelux を release ビルドして導入し、Windows 起動時に掃除するタスクを登録する。

.DESCRIPTION
1. 管理者の確認（-DryRun・-WhatIf では警告だけ）
2. cargo build --release --locked（CARGO_TARGET_DIR は -CargoTargetDirectory、リポジトリの外）
3. antelux.exe を -InstallDirectory へ複製（config.toml・logs の置き場も同じフォルダー）
4. config.toml が無いときだけ作る（実行したユーザーの %LOCALAPPDATA%\Temp を contents モードで指定。あれば上書きしない）
5. インストールした exe で `sweep --dry-run` を実行し、終了コードが0であることを確かめる（0でなければ登録せずに止める。dry-run は何も消さない）
6. タスク「Antelux」を登録（既存があれば置き換える）

タスクは Windows 起動時に SYSTEM で実行する（ログオン前に走らせるため）。
登録直後にタスクを開始しない（開始すると実削除が走るため）。実削除は次の起動時か、手で `antelux sweep` を実行したときだけ。
-Remove はタスクの登録だけを解除する。インストール先のファイルは消さず、場所を表示するだけ（削除は README の手順）。
-DryRun または -WhatIf では、何も変更せず、行う内容だけを表示する。
Claude デスクトップアプリの内側ではなく、通常の管理者 PowerShell（pwsh）から実行すること。

.PARAMETER CargoTargetDirectory
ビルド成果物の置き場。既定は %TEMP%\antelux-build\target。

.PARAMETER InstallDirectory
exe・設定・ログの置き場。既定は %USERPROFILE%\.local\Antelux。

.PARAMETER Remove
タスクの登録を解除する（ファイルは消さない）。

.PARAMETER DryRun
何も変更せず、内容だけを表示する。
#>
[CmdletBinding(SupportsShouldProcess)]
param(
    [string]$CargoTargetDirectory = (Join-Path $env:TEMP 'antelux-build\target'),
    [string]$InstallDirectory = (Join-Path $env:USERPROFILE '.local\Antelux'),
    [switch]$Remove,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'
$preview = $DryRun.IsPresent -or $WhatIfPreference

$repoRoot = Split-Path -Parent $PSScriptRoot
# 相対パスは PowerShell の現在の場所（$PWD）を基準に解決する（GetFullPath はプロセスの作業フォルダー基準でずれる）。
$cargoTarget = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($CargoTargetDirectory)
$installDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($InstallDirectory)
$builtExe = Join-Path $cargoTarget 'release\antelux.exe'
$installedExe = Join-Path $installDir 'antelux.exe'
$configPath = Join-Path $installDir 'config.toml'
$taskName = 'Antelux'
$tempDir = Join-Path $env:LOCALAPPDATA 'Temp'

# 設定ファイルの TOML は、パスを単一引用符（リテラル文字列）で書く（`\` をエスケープしない）。
$configTemplate = @"
# Antelux の設定。target ごとに path（絶対パス）と mode を指定する。
# mode は "contents"（中身だけ・既定）か "whole"（フォルダーごと）。
[[target]]
path = '$tempDir'
mode = "contents"
"@

if ($preview) {
    Write-Host '[DryRun] 何も変更しません。実行する内容:'
}

# 1. 管理者の確認
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    if ($preview) {
        Write-Warning '管理者の PowerShell ではありません。実際の実行には管理者権限が必要です。'
    }
    else {
        throw '管理者として実行した PowerShell で実行してください。'
    }
}

$existing = Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue

if ($Remove) {
    Write-Host ('タスク解除: 名前={0} {1}' -f $taskName, $(if ($existing) { '(登録あり)' } else { '(登録なし)' }))
    if ($existing -and -not $preview) {
        Stop-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue
        Unregister-ScheduledTask -TaskName $taskName -Confirm:$false
        Write-Host ('解除しました: {0}' -f $taskName)
    }
    Write-Host ('インストール先のファイルは消しません: {0}（不要なら README の手順で削除）' -f $installDir)
    return
}

# 2. ビルド
Write-Host ('1. release ビルド: CARGO_TARGET_DIR={0}' -f $cargoTarget)
Write-Host ('   cargo build --release --locked  (作業フォルダー: {0})' -f $repoRoot)
if (-not $preview) {
    # 同じシェルで後に動かす cargo へ持ち越さないよう、元の値に戻す（未設定なら $null の代入で未設定に戻る）。
    $previousCargoTarget = $env:CARGO_TARGET_DIR
    $env:CARGO_TARGET_DIR = $cargoTarget
    Push-Location $repoRoot
    try {
        cargo build --release --locked
        if ($LASTEXITCODE -ne 0) { throw "cargo build が失敗しました (終了コード $LASTEXITCODE)" }
    }
    finally {
        Pop-Location
        $env:CARGO_TARGET_DIR = $previousCargoTarget
    }
    if (-not (Test-Path -LiteralPath $builtExe)) { throw "ビルド成果物がありません: $builtExe" }
}

# 3. exe の複製
Write-Host ('2. 複製: {0} -> {1}' -f $builtExe, $installedExe)
if (-not $preview) {
    New-Item -ItemType Directory -Force -Path $installDir | Out-Null
    Copy-Item -LiteralPath $builtExe -Destination $installedExe -Force
}

# 4. 設定ファイル（あれば触らない）
if (Test-Path -LiteralPath $configPath) {
    Write-Host ('3. 設定ファイル: 既にあるため触りません ({0})' -f $configPath)
}
else {
    # TOML のリテラル文字列は単一引用符を含められないため、雛形を作らず手書きを案内する。
    if ($tempDir.Contains("'")) {
        throw ("TEMP のパスに単一引用符 (') が含まれ、設定の雛形を作れません: {0}`n{1} を手で書いてから、もう一度実行してください（path は TOML の二重引用符の文字列で、`\` を `\\` とエスケープして書く）。" -f $tempDir, $configPath)
    }
    Write-Host ('3. 設定ファイル: 新規作成します ({0})' -f $configPath)
    Write-Host ('   対象: {0} (contents: 中身だけ消す。戻せません)' -f $tempDir)
    if (-not $preview) {
        New-Item -ItemType Directory -Force -Path $installDir | Out-Null
        [System.IO.File]::WriteAllText($configPath, $configTemplate, (New-Object System.Text.UTF8Encoding($false)))
    }
}

# 5. 動作確認（sweep --dry-run は何も消さない。設定に誤りがあれば終了コード2で、登録せずに止める）
Write-Host ('4. 動作確認: {0} sweep --dry-run（終了コード0を確認。0でなければ登録しない）' -f $installedExe)
if (-not $preview) {
    # antelux.exe は GUI サブシステムなので、終了コードは -Wait -PassThru で待って取る。
    $check = Start-Process -FilePath $installedExe -ArgumentList @('sweep', '--dry-run') -WorkingDirectory $installDir -Wait -PassThru -WindowStyle Hidden
    if ($check.ExitCode -ne 0) {
        throw ("sweep --dry-run が終了コード {0} で終わりました。タスクは登録しません。設定 ({1}) を確かめてください（コンソールから antelux.exe sweep --dry-run を実行すると拒否の理由が出ます）。" -f $check.ExitCode, $configPath)
    }
    Write-Host '   確認しました（終了コード 0）'
}

# 6. タスクの登録
Write-Host ('5. タスク登録: 名前={0} {1}' -f $taskName, $(if ($existing) { '(既存を置き換える)' } else { '(新規)' }))
Write-Host ('   実行: "{0}" sweep' -f $installedExe)
Write-Host '   契機: Windows 起動時（StartWhenAvailable は付けない。起動時以外に遅れて走らせない）'
Write-Host '   権限: SYSTEM (ServiceAccount / Highest)'
Write-Host '   優先度: 4、実行時間の上限: 1時間、多重起動: 無視'
Write-Host '   登録直後には開始しません（開始すると実削除が走るため）'
if (-not $preview) {
    # 実行パスに空白があっても動くよう、二重引用符で囲む。
    $action = New-ScheduledTaskAction -Execute ('"{0}"' -f $installedExe) -Argument 'sweep' -WorkingDirectory $installDir
    $trigger = New-ScheduledTaskTrigger -AtStartup
    $principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount -RunLevel Highest
    # 優先度は既定の 7（低い）ではなく 4 にする。
    $settings = New-ScheduledTaskSettingsSet -ExecutionTimeLimit (New-TimeSpan -Hours 1) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew -Priority 4
    Register-ScheduledTask -TaskName $taskName -Description 'Windows 起動時に、設定したフォルダーを最速で消す (Antelux)' -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null
    Write-Host ('登録しました: {0}（開始はしていません）' -f $taskName)
}
