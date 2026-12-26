#requires -Version 5.1
<#
.SYNOPSIS
    Refresh docs/releases.json from GitHub Releases for Oct1AtJoe/FocusWindow.
.DESCRIPTION
    Calls `gh api` using the caller's existing GitHub CLI auth (no hardcoded token)
    and writes a static JSON manifest consumed by docs/app.js. When writing to the
    default docs/releases.json path, also synchronizes fallback metadata in docs/index.html.
#>
param(
    [string]$Repo = 'Oct1AtJoe/FocusWindow',
    [string]$OutputPath = (Join-Path (Split-Path -Parent $PSScriptRoot) 'docs\releases.json'),
    [int]$Limit = 30
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function ConvertTo-ReleaseVersion {
    param([string]$Tag)
    if ($Tag -match '^v?(\d+)\.(\d+)\.(\d+)') {
        return [version]::new([int]$Matches[1], [int]$Matches[2], [int]$Matches[3])
    }
    return [version]::new(0, 0, 0)
}

function ConvertFrom-ReleaseMarkdown {
    param([string]$Body)
    [System.Collections.Generic.List[object]]$sections = New-Object 'System.Collections.Generic.List[object]'
    $currentTitle = '更新内容'
    [System.Collections.Generic.List[string]]$currentItems = New-Object 'System.Collections.Generic.List[string]'
    [System.Collections.Generic.List[string]]$fallbackParagraphs = New-Object 'System.Collections.Generic.List[string]'
    [System.Collections.Generic.List[string]]$paragraphLines = New-Object 'System.Collections.Generic.List[string]'
    $skip = $false

    $flushParagraph = {
        if ($paragraphLines.Count -gt 0) {
            $fallbackParagraphs.Add(($paragraphLines -join ' '))
            $paragraphLines.Clear()
        }
    }

    $flushSection = {
        & $flushParagraph
        if (-not $skip) {
            $chosen = if ($currentItems.Count -gt 0) { $currentItems.ToArray() } else { $fallbackParagraphs.ToArray() }
            if ($null -ne $chosen -and @($chosen).Count -gt 0) {
                $sections.Add([PSCustomObject]@{ title = $currentTitle; items = [string[]]@($chosen) })
            }
        }
        $currentItems.Clear()
        $fallbackParagraphs.Clear()
    }

    $cleanText = {
        param([string]$Text)
        $t = $Text.Trim()
        $t = [regex]::Replace($t, '\*\*(.+?)\*\*', '$1')
        $t = [regex]::Replace($t, '\[(.+?)\]\([^)]+\)', '$1')
        return ($t -replace '`', '')
    }

    $lines = ($Body -replace "`r`n", "`n") -split "`n"
    foreach ($rawLine in $lines) {
        $trimmed = $rawLine.Trim()
        if ([string]::IsNullOrWhiteSpace($trimmed)) {
            & $flushParagraph
            continue
        }
        if ($trimmed.StartsWith('>')) {
            continue
        }
        if ($trimmed -match '^#{2,3}\s+(.+)$') {
            & $flushSection
            $heading = $Matches[1].Trim()
            # 跳过重复的版本标题和校验/产物段（页面已结构化展示大小与 SHA-256）
            $skip = ($heading -match '校验|产物|^Focus Window v\d')
            $currentTitle = $heading
            continue
        }
        if ($skip) { continue }
        if ($trimmed -match '^[-*]\s+(.+)$') {
            & $flushParagraph
            $text = & $cleanText $Matches[1]
            if ($rawLine.StartsWith('  ') -and $currentItems.Count -gt 0) {
                $currentItems[$currentItems.Count - 1] = "$($currentItems[$currentItems.Count - 1]) $text"
            } else {
                $currentItems.Add($text)
            }
        } else {
            $paragraphLines.Add((& $cleanText $trimmed))
        }
    }
    & $flushSection
    return ,$sections.ToArray()
}

function Set-HtmlTextById {
    param(
        [string]$Html,
        [string]$Id,
        [string]$EncodedText
    )
    $escapedId = [regex]::Escape($Id)
    $pattern = "(?s)(<([a-zA-Z0-9]+)\b[^>]*\bid=`"$escapedId`"[^>]*>)(.*?)(</\2>)"
    $idMatches = [regex]::Matches($Html, $pattern)
    if ($idMatches.Count -ne 1) {
        throw "Anchor id='$Id' expected 1 match in index.html, found $($idMatches.Count)"
    }
    return [regex]::Replace($Html, $pattern, { param($m) $m.Groups[1].Value + $EncodedText + $m.Groups[4].Value }, 1)
}

function Update-IndexHtmlFallback {
    param(
        [string]$IndexPath,
        [psobject]$LatestRelease
    )
    if (-not (Test-Path -LiteralPath $IndexPath)) {
        throw "Expected fallback target index.html at '$IndexPath', but file was not found."
    }

    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    $html = [System.IO.File]::ReadAllText($IndexPath, $utf8NoBom)
    $nl = if ($html.Contains("`r`n")) { "`r`n" } else { "`n" }

    $inv = [System.Globalization.CultureInfo]::InvariantCulture
    $sizeBytes = [long]$LatestRelease.asset.size
    $mbText = ($sizeBytes / 1MB).ToString('0.00', $inv)
    $bytesFormatted = $sizeBytes.ToString('N0', $inv)

    $tagEsc = [System.Net.WebUtility]::HtmlEncode([string]$LatestRelease.tag)
    $mbEsc = [System.Net.WebUtility]::HtmlEncode("$mbText MB")
    $dateEsc = [System.Net.WebUtility]::HtmlEncode([string]$LatestRelease.date)
    $licenseLong = if ($LatestRelease.license -eq 'proprietary') { '专有软件' } else { '旧版许可' }
    $licenseShort = if ($LatestRelease.license -eq 'proprietary') { '专有' } else { '历史版本' }
    $licenseLongEsc = [System.Net.WebUtility]::HtmlEncode($licenseLong)
    $licenseShortEsc = [System.Net.WebUtility]::HtmlEncode($licenseShort)
    $filenameEsc = [System.Net.WebUtility]::HtmlEncode([string]$LatestRelease.asset.name)
    $sizeFullEsc = [System.Net.WebUtility]::HtmlEncode("$bytesFormatted 字节（$mbText MB）")
    $dlLabelEsc = [System.Net.WebUtility]::HtmlEncode("下载 $($LatestRelease.tag)")
    $shaEsc = [System.Net.WebUtility]::HtmlEncode([string]$LatestRelease.asset.sha256)

    $html = Set-HtmlTextById -Html $html -Id 'hero-version' -EncodedText $tagEsc
    $html = Set-HtmlTextById -Html $html -Id 'hero-size' -EncodedText $mbEsc
    $html = Set-HtmlTextById -Html $html -Id 'dl-version' -EncodedText $tagEsc
    $html = Set-HtmlTextById -Html $html -Id 'dl-license' -EncodedText $licenseLongEsc
    $html = Set-HtmlTextById -Html $html -Id 'dl-filename' -EncodedText $filenameEsc
    $html = Set-HtmlTextById -Html $html -Id 'dl-size' -EncodedText $sizeFullEsc
    $html = Set-HtmlTextById -Html $html -Id 'dl-primary-label' -EncodedText $dlLabelEsc
    $html = Set-HtmlTextById -Html $html -Id 'latest-sha256' -EncodedText $shaEsc

    $datePattern = '(?s)<time\b[^>]*\bid="dl-date"[^>]*>.*?</time>'
    $dateMatches = [regex]::Matches($html, $datePattern)
    if ($dateMatches.Count -ne 1) {
        throw "Anchor id='dl-date' expected 1 <time> match in index.html, found $($dateMatches.Count)"
    }
    $html = [regex]::Replace($html, $datePattern, { param($m) "<time id=`"dl-date`" datetime=`"$dateEsc`">$dateEsc</time>" }, 1)

    $blockPattern = '(?s)<!--\s*fallback-release:start\s*-->.*?<!--\s*fallback-release:end\s*-->'
    $blockMatches = [regex]::Matches($html, $blockPattern)
    if ($blockMatches.Count -ne 1) {
        throw "Anchor 'fallback-release:start/end' expected 1 match in index.html, found $($blockMatches.Count)"
    }

    $lines = New-Object 'System.Collections.Generic.List[string]'
    $lines.Add('<!-- fallback-release:start -->')
    $lines.Add('          <details class="release-item" open>')
    $lines.Add('            <summary>')
    $lines.Add('              <span class="rel-summary-main">')
    $lines.Add("                <span class=`"rel-tag`">$tagEsc</span>")
    $lines.Add("                <span class=`"rel-date`">$dateEsc</span>")
    $lines.Add("                <span class=`"license-chip`">$licenseShortEsc</span>")
    $lines.Add('              </span>')
    $lines.Add("              <span class=`"rel-size`">$mbEsc</span>")
    $lines.Add('            </summary>')
    $lines.Add('            <div class="rel-body">')

    $sections = @($LatestRelease.sections)
    foreach ($sec in $sections) {
        $secItems = @($sec.items)
        if ($secItems.Count -eq 0) { continue }
        $secTitle = if ([string]::IsNullOrWhiteSpace($sec.title)) { '更新内容' } else { [string]$sec.title }
        $lines.Add("              <h4 class=`"rel-sec-title`">$([System.Net.WebUtility]::HtmlEncode($secTitle))</h4>")
        $lines.Add('              <ul class="rel-bullets">')
        foreach ($item in $secItems) {
            $lines.Add("                <li>$([System.Net.WebUtility]::HtmlEncode([string]$item))</li>")
        }
        $lines.Add('              </ul>')
    }

    $lines.Add('              <p class="rel-footer-links">')
    if (-not [string]::IsNullOrWhiteSpace($LatestRelease.asset.sha256)) {
        $lines.Add("                <span>SHA-256：<code>$shaEsc</code></span>")
    }
    $relUrl = [string]$LatestRelease.url
    if (-not [string]::IsNullOrWhiteSpace($relUrl)) {
        if ($relUrl -notmatch '^https://') {
            throw "Unexpected non-HTTPS release URL: '$relUrl'"
        }
        $urlEsc = [System.Net.WebUtility]::HtmlEncode($relUrl)
        $lines.Add("                <a class=`"text-link`" href=`"$urlEsc`" target=`"_blank`" rel=`"noopener noreferrer`">查看该版本 Release</a>")
    }
    $lines.Add('              </p>')
    $lines.Add('            </div>')
    $lines.Add('          </details>')
    $lines.Add('          <!-- fallback-release:end -->')

    $replacementBlock = $lines -join $nl
    $html = [regex]::Replace($html, $blockPattern, { param($m) $replacementBlock }, 1)

    [System.IO.File]::WriteAllText($IndexPath, $html, $utf8NoBom)
    Write-Output "Synced fallback metadata in $IndexPath ($($LatestRelease.tag))"
}

[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false)
$rawJson = & gh api "repos/$Repo/releases?per_page=$Limit"
if ($LASTEXITCODE -ne 0) {
    throw "gh api failed for $Repo (exit $LASTEXITCODE)"
}

$rawReleases = ($rawJson -join "`n") | ConvertFrom-Json
$cutoff = [version]::new(1, 3, 1)
$items = New-Object 'System.Collections.Generic.List[object]'

foreach ($rel in $rawReleases) {
    if ($rel.draft -or $rel.prerelease) { continue }
    $asset = $rel.assets | Where-Object { $_.name -ieq 'FocusWindow.exe' } | Select-Object -First 1
    if (-not $asset) { continue }

    $sha256 = ''
    if ($asset.PSObject.Properties['digest'] -and $asset.digest) {
        $sha256 = ($asset.digest -replace '^sha256:', '').ToLowerInvariant()
    }
    $ver = ConvertTo-ReleaseVersion -Tag $rel.tag_name
    $licenseKind = if ($ver -ge $cutoff) { 'proprietary' } else { 'mit' }
    $published = [string]$rel.published_at
    $datePart = if ($published.Length -ge 10) { $published.Substring(0, 10) } else { $published }
    $name = if ([string]::IsNullOrWhiteSpace($rel.name)) { "Focus Window $($rel.tag_name)" } else { [string]$rel.name }

    $items.Add([PSCustomObject]@{
        tag = [string]$rel.tag_name
        name = $name
        publishedAt = $published
        date = $datePart
        url = [string]$rel.html_url
        license = $licenseKind
        asset = [PSCustomObject]@{
            name = [string]$asset.name
            size = [long]$asset.size
            sha256 = $sha256
            downloadUrl = [string]$asset.browser_download_url
        }
        sections = (ConvertFrom-ReleaseMarkdown -Body ([string]$rel.body))
    })
}

if ($items.Count -eq 0) {
    throw "No published FocusWindow.exe releases found in $Repo"
}

$payload = [PSCustomObject]@{
    latestTag = $items[0].tag
    latestDownloadUrl = "https://github.com/$Repo/releases/latest/download/FocusWindow.exe"
    generatedAt = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
    releases = $items.ToArray()
}

$outDir = Split-Path -Parent $OutputPath
if (-not (Test-Path -LiteralPath $outDir)) {
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null
}
$jsonText = ($payload | ConvertTo-Json -Depth 6) + "`n"
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($OutputPath, $jsonText, $utf8NoBom)
Write-Output "Updated $OutputPath ($($items.Count) releases, latest=$($items[0].tag), sha256=$($items[0].asset.sha256))"

$defaultOutputPath = [System.IO.Path]::GetFullPath((Join-Path (Split-Path -Parent $PSScriptRoot) 'docs\releases.json'))
$resolvedOutputPath = [System.IO.Path]::GetFullPath($OutputPath)
if ([string]::Equals($resolvedOutputPath, $defaultOutputPath, [System.StringComparison]::OrdinalIgnoreCase)) {
    $indexHtmlPath = Join-Path (Split-Path -Parent $resolvedOutputPath) 'index.html'
    Update-IndexHtmlFallback -IndexPath $indexHtmlPath -LatestRelease $items[0]
}
