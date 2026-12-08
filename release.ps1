# Publishes a GitHub release: tag v<version from Cargo.toml> on the pushed HEAD,
# with the signed PoeMarket.exe attached (the file the in-app updater downloads).
#   powershell -NoProfile -ExecutionPolicy Bypass -File release.ps1 -Notes notes.txt
#   -Exe <path>  exe to attach (default dist\PoeMarket\PoeMarket.exe, made by build.bat)
#   -Draft       create it as a draft (publish later on the web page)
# Signs in with the GitHub login git already uses for push (Git Credential Manager);
# the token is only kept in memory and never printed.
param(
    [Parameter(Mandatory = $true)][string]$Notes,
    [string]$Exe = "",
    [switch]$Draft
)

$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
function Fail([string]$msg) { Write-Host "ERROR: $msg" -ForegroundColor Red; exit 1 }

# ---- What to publish -------------------------------------------------------
$version = (Get-Content (Join-Path $root "Cargo.toml") | Select-String '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$tag = "v$version"
$updateRs = Get-Content (Join-Path $root "src\update.rs") -Raw
$repo = [regex]::Match($updateRs, 'pub const REPO: &str = "([^"]+)"').Groups[1].Value
$signer = [regex]::Match($updateRs, 'const SIGNER: &str = "([0-9A-Fa-f]{40})"').Groups[1].Value
if (-not $repo -or -not $signer) { Fail "could not read REPO / SIGNER from src\update.rs" }
if (-not $Exe) { $Exe = Join-Path $root "dist\PoeMarket\PoeMarket.exe" }
if (-not (Test-Path $Exe)) { Fail "$Exe not found - run build.bat first" }
if (-not (Test-Path $Notes)) { Fail "notes file $Notes not found" }
$body = [IO.File]::ReadAllText((Resolve-Path $Notes), [Text.Encoding]::UTF8).Trim()

# The updater only accepts this signer, so an unsigned or foreign exe must not ship.
$sig = Get-AuthenticodeSignature $Exe
if (-not $sig.SignerCertificate -or $sig.SignerCertificate.Thumbprint -ne $signer.ToUpper() -or $sig.Status -eq "HashMismatch") {
    Fail "$Exe is not signed by $signer - run build.bat on the machine with the signing certificate"
}

# ---- The source must be committed and pushed --------------------------------
# The tag marks the source the exe was built from. Only what is compiled into the exe
# matters: README, .gitignore and the like may still be uncommitted.
$buildPaths = @("src", "build.rs", "Cargo.toml", "Cargo.lock", ".cargo", "LICENSE", "THIRD-PARTY-NOTICES.txt")
Push-Location $root
try {
    $dirty = git status --porcelain -- $buildPaths
    if ($dirty) { Fail "uncommitted changes in files built into the exe - commit and push first:`n$($dirty -join "`n")" }
    git fetch --quiet origin
    if ($LASTEXITCODE -ne 0) { Fail "git fetch failed" }
    $head = (git rev-parse HEAD).Trim()
    if (-not (git branch -r --contains $head)) { Fail "HEAD $head is not pushed - push first" }
    # last commit that changed anything compiled into the exe (README-only commits don't count)
    $srcTime = [DateTimeOffset]::FromUnixTimeSeconds([long](git log -1 --format=%ct -- $buildPaths)).LocalDateTime
} finally { Pop-Location }
if ((Get-Item $Exe).LastWriteTime -lt $srcTime) { Fail "$Exe is older than the last source commit - run build.bat again" }

# ---- GitHub login (the one git push uses) ----------------------------------
# The request goes in from a file through cmd: piping it from PowerShell re-encodes it and
# git rejects it ("missing protocol field").
$env:GIT_TERMINAL_PROMPT = "0"
$reqFile = Join-Path $env:TEMP "poemarket_credential_request.txt"
[IO.File]::WriteAllBytes($reqFile, [Text.Encoding]::ASCII.GetBytes("protocol=https`nhost=github.com`n`n"))
try { $cred = cmd /c "git credential fill < `"$reqFile`" 2>nul" } finally { Remove-Item -LiteralPath $reqFile -ErrorAction SilentlyContinue }
$token = ($cred | Where-Object { $_ -like "password=*" } | Select-Object -First 1)
if (-not $token) { Fail "no GitHub login stored for git - push once from this machine first" }
$token = $token.Substring(9)
$headers = @{ Authorization = "Bearer $token"; Accept = "application/vnd.github+json"; "X-GitHub-Api-Version" = "2022-11-28"; "User-Agent" = "PoeMarket-release" }
$api = "https://api.github.com/repos/$repo"

function Call($method, $url, $bytes, $type) {
    try {
        if ($bytes) { return Invoke-RestMethod -Method $method -Uri $url -Headers $headers -Body $bytes -ContentType $type }
        return Invoke-RestMethod -Method $method -Uri $url -Headers $headers
    } catch {
        $code = $_.Exception.Response.StatusCode.value__
        $detail = $_.ErrorDetails.Message
        throw "GitHub $method $url -> $code $detail"
    }
}

try {
    $exists = $true
    try { Call GET "$api/releases/tags/$tag" | Out-Null } catch { if ($_ -match '-> 404') { $exists = $false } else { throw } }
    if ($exists) { Fail "release $tag already exists - raise version in Cargo.toml" }

    Write-Host "Creating release $tag on $repo at $($head.Substring(0, 7)) ..."
    $json = @{ tag_name = $tag; target_commitish = $head; name = $tag; body = $body; draft = [bool]$Draft } | ConvertTo-Json
    $rel = Call POST "$api/releases" ([Text.Encoding]::UTF8.GetBytes($json)) "application/json; charset=utf-8"

    Write-Host "Uploading PoeMarket.exe ..."
    $upload = ($rel.upload_url -replace '\{.*\}$', '') + "?name=PoeMarket.exe"
    $asset = Call POST $upload ([IO.File]::ReadAllBytes((Resolve-Path $Exe))) "application/octet-stream"
    Write-Host "Done: $($rel.html_url)"
    Write-Host "      $($asset.browser_download_url) ($($asset.size) bytes)"
} catch {
    if ($rel -and -not $asset) {
        Write-Host "The release was created without the exe: attach PoeMarket.exe on $($rel.html_url) (edit)," -ForegroundColor Yellow
        Write-Host "or delete that release and run this again." -ForegroundColor Yellow
    }
    Fail "$_"
} finally {
    $token = $null; $headers = $null
}
