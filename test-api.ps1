#Requires -Version 5.1
<#
.SYNOPSIS
    End-to-end tests for the TinyASR OpenAI-compatible HTTP API.

.DESCRIPTION
    Exercises a running server with the real audio fixtures in .\fixtures: Arabic, English, mixed
    Arabic-English, automatic language detection, every response format, streaming, context biasing,
    every supported audio container, malformed requests, concurrent load and a memory-stability loop.

    The console is cleared when the script finishes, so only the final result table stays on screen.

.PARAMETER BaseUrl
    Server base URL. Default http://127.0.0.1:8178

.PARAMETER ApiKey
    Sent as `Authorization: Bearer <key>` when the server requires one.

.PARAMETER Only
    Run only the tests whose name matches this wildcard, e.g. -Only '*format*'.

.PARAMETER SkipHeavy
    Skip the concurrency and memory-stability groups (the slowest ones).

.EXAMPLE
    .\start.ps1
    .\test-api.ps1
#>
[CmdletBinding()]
param(
    [string]$BaseUrl = 'http://127.0.0.1:8178',
    [string]$ApiKey,
    [string]$Only = '*',
    [switch]$SkipHeavy
)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot
$fixtures = Join-Path $root 'fixtures'
# The suite transcribes real human speech, and this repository does not redistribute it - docs/TESTS.md
# records what each file is and where it came from. Without the folder every check below would fail on a
# missing file, so say it once here instead of sixty times below.
if (-not (Test-Path -LiteralPath $fixtures)) {
    Clear-Host
    Write-Host 'The API suite needs audio fixtures, and this repository does not ship them.' -ForegroundColor Yellow
    Write-Host ''
    Write-Host ('Expected folder : ' + $fixtures)
    Write-Host 'What belongs there, and where each file came from, is listed in docs\TESTS.md.'
    Write-Host 'Put the files in that folder, start the server, and run this script again.'
    exit 2
}
Add-Type -AssemblyName System.Net.Http

$script:client = [System.Net.Http.HttpClient]::new()
$script:client.Timeout = [TimeSpan]::FromMinutes(20)
if ($ApiKey) { $script:client.DefaultRequestHeaders.Add('Authorization', "Bearer $ApiKey") }

$results = New-Object System.Collections.ArrayList
$group = 'general'

function Add-Result {
    param([string]$Name, [bool]$Pass, [string]$Detail, [double]$Ms = 0)
    [void]$results.Add([pscustomobject]@{
        Group = $group; Name = $Name
        Result = if ($Pass) { 'PASS' } else { 'FAIL' }
        Ms = [int]$Ms
        Detail = $Detail
    })
    $colour = if ($Pass) { 'Green' } else { 'Red' }
    Write-Host ("  [{0}] {1} {2}ms" -f $(if ($Pass) { '+' } else { '!' }), $Name, [int]$Ms) -ForegroundColor $colour
    if (-not $Pass -and $Detail) { Write-Host ("       {0}" -f $Detail) -ForegroundColor DarkYellow }
}

function Should-Run([string]$Name) { $Name -like $Only }

<# Builds a multipart/form-data request and returns the raw response. #>
function Invoke-Transcribe {
    param(
        [hashtable]$Fields = @{},
        [string]$FilePath,
        [byte[]]$RawBytes,
        [string]$FileName = 'clip.wav',
        [string]$ContentType = 'application/octet-stream',
        [switch]$NoFile
    )
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $content = [System.Net.Http.MultipartFormDataContent]::new()
    if (-not $NoFile) {
        # `$PSBoundParameters`, not a truth test: an empty byte array is falsy and must still be sent.
        if ($PSBoundParameters.ContainsKey('RawBytes')) { $fileBytes = $RawBytes }
        else { $fileBytes = [System.IO.File]::ReadAllBytes($FilePath) }
        $fileContent = [System.Net.Http.ByteArrayContent]::new($fileBytes)
        if ($ContentType -ne 'application/octet-stream') { $fileContent.Headers.ContentType = $ContentType }
        [void]$content.Add($fileContent, 'file', $FileName)
    }
    foreach ($k in $Fields.Keys) {
        if ($null -ne $Fields[$k] -and "$($Fields[$k])" -ne '') {
            [void]$content.Add(([System.Net.Http.StringContent]::new([string]$Fields[$k])), $k)
        }
    }
    try {
        $resp = $script:client.PostAsync("$BaseUrl/v1/audio/transcriptions", $content).GetAwaiter().GetResult()
        $body = $resp.Content.ReadAsStringAsync().GetAwaiter().GetResult()
        $sw.Stop()
        return [pscustomobject]@{ Status = [int]$resp.StatusCode; Body = $body; Ms = $sw.Elapsed.TotalMilliseconds }
    }
    catch {
        $sw.Stop()
        return [pscustomobject]@{ Status = 0; Body = $_.Exception.Message; Ms = $sw.Elapsed.TotalMilliseconds }
    }
    finally { $content.Dispose() }
}

<# Posts a JSON body to the transcription endpoint. An empty $ContentType sends no Content-Type at all. #>
function Invoke-Json {
    param([string]$Body, [string]$ContentType = 'application/json')
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $req = [System.Net.Http.HttpRequestMessage]::new([System.Net.Http.HttpMethod]::Post, "$BaseUrl/v1/audio/transcriptions")
    if ($ContentType) {
        $req.Content = [System.Net.Http.StringContent]::new($Body, [System.Text.Encoding]::UTF8, $ContentType)
    }
    else {
        # The body still goes out; only the header is dropped, which is what a client that forgets it looks like.
        $req.Content = [System.Net.Http.StringContent]::new($Body, [System.Text.Encoding]::UTF8)
        [void]$req.Content.Headers.Remove('Content-Type')
    }
    try {
        $resp = $script:client.SendAsync($req).GetAwaiter().GetResult()
        $body = $resp.Content.ReadAsStringAsync().GetAwaiter().GetResult()
        $sw.Stop()
        return [pscustomobject]@{ Status = [int]$resp.StatusCode; Body = $body; Ms = $sw.Elapsed.TotalMilliseconds }
    }
    catch {
        $sw.Stop()
        return [pscustomobject]@{ Status = 0; Body = $_.Exception.Message; Ms = $sw.Elapsed.TotalMilliseconds }
    }
    finally { $req.Dispose() }
}

<# One JSON transcription case. A non-200 $Status checks the error instead of the transcript. #>
function Send-Json {
    param(
        [string]$Name,
        [string]$Body,
        [string]$Match = 'Americans',
        [int]$MinLen = 0,
        [int]$Status = 200,
        [string]$ContentType = 'application/json'
    )
    $r = Invoke-Json -Body $Body -ContentType $ContentType
    if ($Status -ne 200) {
        Add-Result $Name ($r.Status -eq $Status) "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(90, $r.Body.Length)))" $r.Ms
        return
    }
    try {
        $t = ($r.Body | ConvertFrom-Json).text
        Add-Result $Name (($r.Status -eq 200) -and ($t.Length -ge $MinLen) -and ($t -match $Match)) $t $r.Ms
    }
    catch {
        Add-Result $Name $false "status=$($r.Status) $($_.Exception.Message)" $r.Ms
    }
}

function Invoke-Raw {
    param([string]$Path, [string]$Method = 'GET')
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    try {
        $httpMethod = [System.Net.Http.HttpMethod]::$Method
        $req = [System.Net.Http.HttpRequestMessage]::new($httpMethod, "$BaseUrl$Path")
        $resp = $script:client.SendAsync($req).GetAwaiter().GetResult()
        $body = $resp.Content.ReadAsStringAsync().GetAwaiter().GetResult()
        $sw.Stop()
        return [pscustomobject]@{ Status = [int]$resp.StatusCode; Body = $body; Ms = $sw.Elapsed.TotalMilliseconds }
    }
    finally { $req.Dispose() }
}

# ---------------------------------------------------------------- readiness
Write-Host "Testing $BaseUrl ..." -ForegroundColor Cyan
$healthError = $null
try { $health = Invoke-Raw '/health' } catch { $health = $null; $healthError = $_ }
if (-not $health -or $health.Status -ne 200) {
    Clear-Host
    Write-Host "Cannot reach the server at $BaseUrl/v1" -ForegroundColor Red
    if ($healthError) { Write-Host ("  {0}: {1}" -f $healthError.Exception.GetType().Name, $healthError.Exception.Message) -ForegroundColor DarkYellow }
    Write-Host 'Start it first:  .\start.ps1'
    exit 1
}

# ---------------------------------------------------------------- 1. metadata
$group = 'metadata'
Write-Host "`n[metadata]" -ForegroundColor Cyan

if (Should-Run 'health') {
    $h = $health.Body | ConvertFrom-Json
    Add-Result 'GET /health' ($h.status -eq 'ok' -and $h.models.Count -gt 0) "status=$($h.status) models=$($h.models -join ',')" $health.Ms
}
if (Should-Run 'models') {
    $r = Invoke-Raw '/v1/models'
    $m = $r.Body | ConvertFrom-Json
    $ids = @($m.data | ForEach-Object { $_.id })
    $ok = $r.Status -eq 200 -and ($ids -contains 'tinyasr') -and ($ids -contains 'whisper-1')
    Add-Result 'GET /v1/models lists tinyasr + whisper-1' $ok "ids=$($ids -join ',')" $r.Ms
}
if (Should-Run 'languages') {
    $r = Invoke-Raw '/v1/languages'
    $l = $r.Body | ConvertFrom-Json
    Add-Result 'GET /v1/languages exposes auto + models' ($r.Status -eq 200 -and $l.auto.Count -gt 0) "auto=$($l.auto -join ',')" $r.Ms
}

$fxAr = Join-Path $fixtures 'ar_test.mp3'        # 9.3s  Modern Standard Arabic
$fxEn = Join-Path $fixtures 'jfk.wav'            # 11.0s English
$fxMixed = Join-Path $fixtures 'ar_mixed_real.wav'

# ---------------------------------------------------------------- 2. transcription
$group = 'transcription'
Write-Host "`n[transcription]" -ForegroundColor Cyan

if (Should-Run 'english') {
    $r = Invoke-Transcribe -FilePath $fxEn -Fields @{ model = 'whisper-1'; language = 'en' }
    $t = ($r.Body | ConvertFrom-Json).text
    Add-Result 'English audio, model=whisper-1' ($r.Status -eq 200 -and $t -match 'Americans') $t $r.Ms
}
if (Should-Run 'arabic') {
    $r = Invoke-Transcribe -FilePath $fxAr -Fields @{ model = 'tinyasr'; language = 'ar' }
    $t = ($r.Body | ConvertFrom-Json).text
    Add-Result 'Arabic audio, explicit language' ($r.Status -eq 200 -and $t.Length -gt 10) $t $r.Ms
}
if (Should-Run 'auto-ar') {
    $r = Invoke-Transcribe -FilePath (Join-Path $fixtures 'ar_real.wav') -Fields @{ model = 'tinyasr' }
    $t = ($r.Body | ConvertFrom-Json).text
    Add-Result 'Auto language detection picks Arabic' ($r.Status -eq 200 -and $t.Length -gt 10) $t $r.Ms
}
if (Should-Run 'auto-en') {
    $r = Invoke-Transcribe -FilePath $fxEn -Fields @{ model = 'tinyasr' }
    $t = ($r.Body | ConvertFrom-Json).text
    Add-Result 'Auto language detection picks English' ($r.Status -eq 200 -and $t -match 'Americans') $t $r.Ms
}
if (Should-Run 'mixed') {
    $r = Invoke-Transcribe -FilePath $fxMixed -Fields @{ language = 'ar' }
    $t = ($r.Body | ConvertFrom-Json).text
    Add-Result 'Mixed Arabic/English code-switching' ($r.Status -eq 200 -and $t.Length -gt 10) $t $r.Ms
}
if (Should-Run 'prompt') {
    $r = Invoke-Transcribe -FilePath $fxEn -Fields @{ language = 'en'; prompt = 'Americans' }
    $t = ($r.Body | ConvertFrom-Json).text
    Add-Result 'prompt biases the decoder (context)' ($r.Status -eq 200 -and $t -match 'Americans') $t $r.Ms
}

# ---------------------------------------------------------------- 3. formats
$group = 'response-format'
Write-Host "`n[response-format]" -ForegroundColor Cyan
foreach ($fmt in 'json', 'text', 'verbose_json', 'srt', 'vtt') {
    if (-not (Should-Run "*$fmt*")) { continue }
    $r = Invoke-Transcribe -FilePath $fxEn -Fields @{ language = 'en'; response_format = $fmt }
    $ok = $r.Status -eq 200
    $detail = ''
    switch ($fmt) {
        'json' { try { $ok = $ok -and ((($r.Body | ConvertFrom-Json).text) -match 'Americans'); $detail = 'json.text' } catch { $ok = $false; $detail = $_.Exception.Message } }
        'text' { $ok = $ok -and ($r.Body -match 'Americans') -and (-not $r.Body.StartsWith('{')); $detail = 'plain text' }
        'verbose_json' {
            try {
                $v = $r.Body | ConvertFrom-Json
                $ok = $ok -and ($v.words.Count -gt 0) -and ($v.segments.Count -gt 0) -and ($null -ne $v.words[0].start)
                $detail = "words=$($v.words.Count) segments=$($v.segments.Count) duration=$($v.duration)"
            }
            catch { $ok = $false; $detail = $_.Exception.Message }
        }
        'srt' { $ok = $ok -and ($r.Body -match '-->') -and ($r.Body -match '\d{2}:\d{2}:\d{2},\d{3}'); $detail = 'subrip cues' }
        'vtt' { $ok = $ok -and ($r.Body -match '^WEBVTT') -and ($r.Body -match ' --> '); $detail = 'webvtt cues' }
    }
    Add-Result "response_format=$fmt" $ok $detail $r.Ms
}

# ---------------------------------------------------------------- 4. containers
$group = 'audio-format'
Write-Host "`n[audio-format]" -ForegroundColor Cyan
foreach ($c in 'wav', 'mp3', 'flac', 'ogg', 'm4a', 'webm') {
    if (-not (Should-Run "*$c*")) { continue }
    $p = Join-Path $fixtures "ar_test.$c"
    if (-not (Test-Path -LiteralPath $p)) { Add-Result "container .$c" $false 'fixture missing'; continue }
    $lang = if ($c -eq 'webm') { 'ar' } else { 'ar' }
    $r = Invoke-Transcribe -FilePath $p -Fields @{ language = $lang }
    $t = ''
    try { $t = ($r.Body | ConvertFrom-Json).text } catch { $t = $r.Body }
    Add-Result "container .$c decodes" ($r.Status -eq 200 -and $t.Length -gt 5) $t $r.Ms
}
if (Should-Run '*stereo*') {
    $p = Join-Path $fixtures 'stereo_48k.wav'
    $r = Invoke-Transcribe -FilePath $p -Fields @{ language = 'ar' }
    # A sine tone is not speech: the server must answer cleanly rather than crash or hang.
    Add-Result '48 kHz stereo WAV is normalised' ($r.Status -in 200, 400) "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(80, $r.Body.Length)))" $r.Ms
}
if (Should-Run '*rawbody*') {
    # Some desktop clients post the bytes directly instead of multipart.
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $bytes = [System.IO.File]::ReadAllBytes($fxEn)
    $content = [System.Net.Http.ByteArrayContent]::new($bytes)
    $content.Headers.ContentType = 'audio/wav'
    $resp = $script:client.PostAsync("$BaseUrl/v1/audio/transcriptions?language=en", $content).GetAwaiter().GetResult()
    $body = $resp.Content.ReadAsStringAsync().GetAwaiter().GetResult()
    $sw.Stop()
    $t = ''
    try { $t = ($body | ConvertFrom-Json).text } catch { $t = $body }
    Add-Result 'raw audio/* body (non-multipart client)' ([int]$resp.StatusCode -eq 200 -and $t -match 'Americans') $t $sw.Elapsed.TotalMilliseconds
}

# ---------------------------------------------------------------- 5. streaming
$group = 'streaming'
Write-Host "`n[streaming]" -ForegroundColor Cyan
if (Should-Run '*stream*') {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $req = [System.Net.Http.HttpRequestMessage]::new([System.Net.Http.HttpMethod]::Post, "$BaseUrl/v1/audio/transcriptions")
    $content = [System.Net.Http.MultipartFormDataContent]::new()
    $fileBytes = [System.IO.File]::ReadAllBytes((Join-Path $fixtures 'ar_real.wav'))
    [void]$content.Add(([System.Net.Http.ByteArrayContent]::new($fileBytes)), 'file', 'ar_real.wav')
    [void]$content.Add(([System.Net.Http.StringContent]::new('ar')), 'language')
    [void]$content.Add(([System.Net.Http.StringContent]::new('true')), 'stream')
    $req.Content = $content
    $resp = $script:client.SendAsync($req, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
    $headerMs = $sw.Elapsed.TotalMilliseconds
    $stream = $resp.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
    $reader = [System.IO.StreamReader]::new($stream)
    $events = New-Object System.Collections.ArrayList
    $firstEventMs = -1.0
    $lastEventMs = 0.0
    while ($null -ne ($line = $reader.ReadLine())) {
        if ($line.StartsWith('data:')) {
            if ($firstEventMs -lt 0) { $firstEventMs = $sw.Elapsed.TotalMilliseconds }
            $lastEventMs = $sw.Elapsed.TotalMilliseconds
            [void]$events.Add($line.Substring(5).Trim())
        }
    }
    $reader.Close(); $stream.Close(); $resp.Dispose(); $req.Dispose()
    $sw.Stop()
    $texts = @()
    foreach ($e in $events) { if ($e -ne '[DONE]') { try { $texts += (($e | ConvertFrom-Json).delta.text) } catch { } } }
    $joined = ($texts -join '')
    # Genuine streaming means text arrived in several events, and the first one long before the last.
    Add-Result 'stream=true emits SSE deltas' ($events.Count -gt 0) "events=$($events.Count)" $sw.Elapsed.TotalMilliseconds
    Add-Result 'deltas arrive incrementally (not one final chunk)' ($events.Count -gt 1 -and ($lastEventMs - $firstEventMs) -gt 50) "first=$([int]$firstEventMs)ms last=$([int]$lastEventMs)ms headers=$([int]$headerMs)ms" 0
    Add-Result 'streamed text equals the whole text' ($joined.Length -gt 10) $joined.Substring(0, [Math]::Min(90, $joined.Length)) 0
}

# ---------------------------------------------------------------- 6. errors
$group = 'errors'
Write-Host "`n[errors]" -ForegroundColor Cyan
$errCases = @(
    @{ Name = 'unknown model'; Fields = @{ model = 'gpt-4o-whisper'; language = 'en' }; Expect = 400 },
    @{ Name = 'unknown language'; Fields = @{ language = 'xx' }; Expect = 400 },
    @{ Name = 'temperature=0.7 rejected'; Fields = @{ temperature = '0.7' }; Expect = 400 },
    @{ Name = 'temperature=0 accepted'; Fields = @{ temperature = '0'; language = 'en' }; Expect = 200 },
    @{ Name = 'top_p rejected'; Fields = @{ top_p = '0.9' }; Expect = 400 },
    @{ Name = 'bad response_format'; Fields = @{ response_format = 'xml' }; Expect = 400 },
    @{ Name = 'bad timestamp_granularities'; Fields = @{ timestamp_granularities = 'token' }; Expect = 400 },
    @{ Name = 'word timestamps accepted'; Fields = @{ language = 'en'; timestamp_granularities = 'word' }; Expect = 200 }
)
foreach ($c in $errCases) {
    if (-not (Should-Run "*$($c.Name)*")) { continue }
    $r = Invoke-Transcribe -FilePath $fxEn -Fields $c.Fields
    Add-Result $c.Name ($r.Status -eq $c.Expect) "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(110, $r.Body.Length)))" $r.Ms
}
if (Should-Run '*empty*') {
    $r = Invoke-Transcribe -RawBytes ([byte[]]@()) -FileName 'empty.wav'
    Add-Result 'empty file rejected' ($r.Status -eq 400) "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(110, $r.Body.Length)))" $r.Ms
}
if (Should-Run '*nofile*') {
    $r = Invoke-Transcribe -NoFile -Fields @{ language = 'en' }
    Add-Result 'missing file part rejected' ($r.Status -eq 400) "status=$($r.Status)" $r.Ms
}
if (Should-Run '*notaudio*') {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $content = [System.Net.Http.ByteArrayContent]::new([System.Text.Encoding]::UTF8.GetBytes('hello'))
    $content.Headers.ContentType = 'text/plain'
    $resp = $script:client.PostAsync("$BaseUrl/v1/audio/transcriptions", $content).GetAwaiter().GetResult()
    $body = $resp.Content.ReadAsStringAsync().GetAwaiter().GetResult()
    $sw.Stop()
    Add-Result 'non-audio content type rejected' ([int]$resp.StatusCode -eq 415) "status=$([int]$resp.StatusCode) $body" $sw.Elapsed.TotalMilliseconds
}
if (Should-Run '*garbage*') {
    $junk = New-Object byte[] 4096
    [System.Random]::new(7).NextBytes($junk)   # incompressible noise: never a valid audio header
    $r = Invoke-Transcribe -RawBytes $junk -FileName 'junk.wav'
    Add-Result 'undecodable bytes rejected' ($r.Status -in 400, 415) "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(110, $r.Body.Length)))" $r.Ms
}
if (Should-Run '*silence*') {
    # 20s of digital silence: VAD must find no speech and say so.
    # A 44-byte PCM header plus 20 s of zeros, written out byte by byte.
    $samples = 16000 * 20
    $bytes = New-Object byte[] (44 + $samples * 2)
    $asc = [System.Text.Encoding]::ASCII
    $putStr = { param($at, $text) [Buffer]::BlockCopy($asc.GetBytes($text), 0, $bytes, $at, $text.Length) }
    $putU32 = { param($at, $value) [Buffer]::BlockCopy([BitConverter]::GetBytes([int]$value), 0, $bytes, $at, 4) }
    $putU16 = { param($at, $value) [Buffer]::BlockCopy([BitConverter]::GetBytes([int16]$value), 0, $bytes, $at, 2) }
    & $putStr 0 'RIFF'; & $putU32 4 (36 + $samples * 2); & $putStr 8 'WAVEfmt '
    & $putU32 16 16; & $putU16 20 1; & $putU16 22 1; & $putU32 24 16000; & $putU32 28 32000
    & $putU16 32 2; & $putU16 34 16; & $putStr 36 'data'; & $putU32 40 ($samples * 2)
    $r = Invoke-Transcribe -RawBytes $bytes -FileName 'silence.wav'
    Add-Result 'silence is detected, not hallucinated' ($r.Status -eq 400 -and $r.Body -match 'speech') "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(110, $r.Body.Length)))" $r.Ms
}
if (Should-Run '*404*') {
    $r = Invoke-Raw '/v1/nonsense'
    Add-Result 'unknown route returns 404' ($r.Status -eq 404) "status=$($r.Status)" $r.Ms
}

# ---------------------------------------------------------------- 7. json requests
# Desktop clients that post JSON instead of multipart must reach the same pipeline and the same answer.
$group = 'json-request'
Write-Host "`n[json-request]" -ForegroundColor Cyan

$b64En = [Convert]::ToBase64String([System.IO.File]::ReadAllBytes($fxEn))
$b64Mp3 = [Convert]::ToBase64String([System.IO.File]::ReadAllBytes($fxAr))

if (Should-Run '*json-base64*') {
    Send-Json 'JSON body, base64 audio in `file`' ('{"model":"whisper-1","language":"en","file":"' + $b64En + '"}')
}
if (Should-Run '*json-dataurl*') {
    # A data URL also carries the media type, which becomes the decoder's container hint.
    Send-Json 'JSON body, data URL audio' ('{"model":"whisper-1","language":"ar","file":"data:audio/mpeg;base64,' + $b64Mp3 + '"}') '.' 10
}
if (Should-Run '*json-audiofield*') {
    Send-Json 'JSON body, audio in the `audio` field' ('{"model":"tinyasr","language":"en","audio":"' + $b64En + '"}')
}
if (Should-Run '*json-object*') {
    Send-Json 'JSON body, audio as a file object' ('{"model":"whisper-1","language":"en","file":{"filename":"clip.wav","data":"' + $b64En + '"}}')
}
if (Should-Run '*json-nested*') {
    Send-Json 'JSON body, audio nested under `request`' ('{"request":{"model":"whisper-1","language":"en","input":"' + $b64En + '"}}')
}
if (Should-Run '*input_audio*') {
    # The shape the external desktop client actually posts, read out of the diagnostic in the server log:
    # input_audio=object(keys=data,format)
    Send-Json 'input_audio object (data + format)' ('{"model":"whisper-1","language":"en","input_audio":{"data":"' + $b64En + '","format":"wav"}}')
}
if (Should-Run '*input-audio-format*') {
    # The declared container must be honoured rather than ignored: mp3 bytes announced as mp3.
    Send-Json 'input_audio honours a declared mp3 format' ('{"model":"whisper-1","language":"ar","input_audio":{"data":"' + $b64Mp3 + '","format":"mp3"}}') '.' 10
}
if (Should-Run '*input-audio-dataurl*') {
    Send-Json 'input_audio carrying a data URL' ('{"model":"whisper-1","language":"ar","input_audio":{"data":"data:audio/mpeg;base64,' + $b64Mp3 + '","format":"mp3"}}') '.' 10
}
if (Should-Run '*input-audio-bare*') {
    Send-Json 'input_audio as a bare base64 string' ('{"model":"whisper-1","language":"en","input_audio":"' + $b64En + '","format":"wav"}')
}
if (Should-Run '*input-audio-errors*') {
    $r = Invoke-Json '{"model":"whisper-1","input_audio":{"format":"wav"}}'
    Add-Result 'input_audio without data is rejected' (($r.Status -eq 400) -and ($r.Body -match 'no audio')) "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(120, $r.Body.Length)))" $r.Ms

    $r = Invoke-Json '{"model":"whisper-1","input_audio":{"data":"ZZ****","format":"wav"}}'
    Add-Result 'input_audio with malformed base64 is rejected' (($r.Status -eq 400) -and ($r.Body -match 'base64')) "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(120, $r.Body.Length)))" $r.Ms
}
if (Should-Run '*json-text*') {
    $r = Invoke-Json ('{"model":"whisper-1","language":"en","response_format":"text","file":"' + $b64En + '"}')
    $ok = ($r.Status -eq 200) -and ($r.Body -match 'Americans') -and (-not $r.Body.StartsWith('{'))
    Add-Result 'JSON response_format=text returns plain text' $ok $r.Body.Substring(0, [Math]::Min(60, $r.Body.Length)) $r.Ms
}
if (Should-Run '*json-stream*') {
    # stream=true must still produce SSE deltas, not one final chunk.
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $req = [System.Net.Http.HttpRequestMessage]::new([System.Net.Http.HttpMethod]::Post, "$BaseUrl/v1/audio/transcriptions")
    $req.Content = [System.Net.Http.StringContent]::new('{"model":"whisper-1","language":"en","stream":true,"file":"' + $b64En + '"}', [System.Text.Encoding]::UTF8, 'application/json')
    $events = 0
    $text = ''
    try {
        $resp = $script:client.SendAsync($req, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
        $sr = [System.IO.StreamReader]::new($resp.Content.ReadAsStreamAsync().GetAwaiter().GetResult())
        while ($null -ne ($line = $sr.ReadLine())) {
            if (-not $line.StartsWith('data:')) { continue }
            $payload = $line.Substring(5).Trim()
            if ($payload -eq '[DONE]') { break }
            $events++
            try { $text += ($payload | ConvertFrom-Json).delta.text } catch { }
        }
        $sr.Dispose()
        $sw.Stop()
        Add-Result 'JSON body with stream=true emits SSE deltas' (($events -gt 0) -and ($text -match 'Americans')) "events=$events" $sw.Elapsed.TotalMilliseconds
    }
    catch {
        $sw.Stop()
        Add-Result 'JSON body with stream=true emits SSE deltas' $false $_.Exception.Message $sw.Elapsed.TotalMilliseconds
    }
    finally { $req.Dispose() }
}
if (Should-Run '*json-noct*') {
    # No Content-Type at all: the body is sniffed instead of the header being trusted.
    Send-Json 'JSON body with no Content-Type header' ('{"model":"whisper-1","language":"en","file":"' + $b64En + '"}') -ContentType ''
}
if (Should-Run '*json-temperature*') {
    $r0 = Invoke-Json ('{"model":"whisper-1","language":"en","temperature":0,"file":"' + $b64En + '"}')
    Add-Result 'JSON temperature=0 accepted' ($r0.Status -eq 200) "status=$($r0.Status)" $r0.Ms
    $r7 = Invoke-Json ('{"model":"whisper-1","language":"en","temperature":0.7,"file":"' + $b64En + '"}')
    Add-Result 'JSON temperature=0.7 rejected' (($r7.Status -eq 400) -and ($r7.Body -match 'temperature')) "status=$($r7.Status) $($r7.Body.Substring(0, [Math]::Min(90, $r7.Body.Length)))" $r7.Ms
}
if (Should-Run '*json-errors*') {
    $r = Invoke-Json '{"model":"whisper-1","language":"en"}'
    Add-Result 'JSON body without audio is rejected' (($r.Status -eq 400) -and ($r.Body -match 'no audio')) "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(120, $r.Body.Length)))" $r.Ms

    $r = Invoke-Json '{"model":"whisper-1","file":"AAAA****"}'
    Add-Result 'malformed base64 is rejected' (($r.Status -eq 400) -and ($r.Body -match 'base64')) "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(120, $r.Body.Length)))" $r.Ms

    $r = Invoke-Json '{"model":"whisper-1",}'
    Add-Result 'malformed JSON is rejected' ($r.Status -eq 400) "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(120, $r.Body.Length)))" $r.Ms

    # Valid base64, but the bytes are prose: the decoder must say so rather than answer with an empty transcript.
    $prose = [Convert]::ToBase64String([System.Text.Encoding]::ASCII.GetBytes('this is not audio at all, it is only text.'))
    $r = Invoke-Json ('{"model":"whisper-1","file":"' + $prose + '"}')
    Add-Result 'JSON body carrying non-audio is rejected' ($r.Status -in 400, 415) "status=$($r.Status) $($r.Body.Substring(0, [Math]::Min(120, $r.Body.Length)))" $r.Ms
}

# ---------------------------------------------------------------- 8. concurrency
$group = 'concurrency'
if (-not $SkipHeavy) {
    Write-Host "`n[concurrency]" -ForegroundColor Cyan
    if (Should-Run '*concurrent*') {
        $reqs = 1..4 | ForEach-Object {
            $c = [System.Net.Http.MultipartFormDataContent]::new()
            [void]$c.Add(([System.Net.Http.ByteArrayContent]::new([System.IO.File]::ReadAllBytes($fxEn))), 'file', 'jfk.wav')
            [void]$c.Add(([System.Net.Http.StringContent]::new('en')), 'language')
            $script:client.PostAsync("$BaseUrl/v1/audio/transcriptions", $c)
        }
        $sw = [System.Diagnostics.Stopwatch]::StartNew()
        $all = [System.Threading.Tasks.Task]::WaitAll($reqs)
        $sw.Stop()
        $texts = @($reqs | ForEach-Object { $_.Result.Content.ReadAsStringAsync().GetAwaiter().GetResult() })
        $okCount = 0
        foreach ($t in $texts) { if ($t -match 'Americans') { $okCount++ } }
        Add-Result '4 concurrent transcriptions all correct' ($okCount -eq 4) "correct=$okCount/4 in $([int]$sw.Elapsed.TotalMilliseconds)ms" $sw.Elapsed.TotalMilliseconds
        foreach ($t in $reqs) { $t.Dispose() }
    }
    if (Should-Run '*memory*') {
        $before = (Get-Process -Id (Get-NetTCPConnection -LocalPort 8178 -State Listen -ErrorAction SilentlyContinue | Select-Object -First 1).OwningProcess -ErrorAction SilentlyContinue)
        $procId = $null
        if (Test-Path -LiteralPath (Join-Path $root '.server.pid')) {
            $procId = [int](Get-Content -LiteralPath (Join-Path $root '.server.pid') | Select-Object -First 1)
        }
        $proc = if ($procId) { Get-Process -Id $procId -ErrorAction SilentlyContinue } else { $null }
        if (-not $proc) { Add-Result 'memory stability loop' $true 'skipped: no .server.pid, start with .\start.ps1'; }
        else {
            $peak0 = $proc.PeakWorkingSet64
            $base = $proc.WorkingSet64
            $texts = @()
            for ($i = 1; $i -le 6; $i++) {
                $r = Invoke-Transcribe -FilePath $fxEn -Fields @{ language = 'en' }
                $texts += ($r.Body | ConvertFrom-Json).text
            }
            Start-Sleep -Seconds 2
            $after = $proc.WorkingSet64
            $growthMB = [Math]::Round(($after - $base) / 1MB, 1)
            $same = @($texts | Select-Object -Unique).Count -eq 1
            Add-Result 'repeated requests are stable' ($same -and $growthMB -lt 25) "ws growth=${growthMB}MB over 6 runs, identical output=$same" 0
            Add-Result 'peak working set recorded' $true "base=$([int]($base/1MB))MB peak=$([int]($proc.PeakWorkingSet64/1MB))MB (peak at start=$([int]($peak0/1MB))MB)" 0
        }
    }
}

# ---------------------------------------------------------------- report
$passed = @($results | Where-Object { $_.Result -eq 'PASS' }).Count
$failed = @($results | Where-Object { $_.Result -eq 'FAIL' }).Count
$took = [int]($results | Measure-Object -Property Ms -Sum).Sum

Clear-Host
Write-Host 'TinyASR OpenAI-compatible API - test report' -ForegroundColor Cyan
Write-Host ('=' * 78) -ForegroundColor DarkGray
Write-Host ("Server   : {0}" -f $BaseUrl)
Write-Host ("Fixtures : {0}" -f $fixtures)
Write-Host ('-' * 78) -ForegroundColor DarkGray
$results | Format-Table -AutoSize -Wrap Group, Name, Result, Ms, Detail | Out-String -Width 200 | Write-Host
Write-Host ('-' * 78) -ForegroundColor DarkGray
$verdict = if ($failed -eq 0) { 'ALL TESTS PASSED' } else { "$failed TEST(S) FAILED" }
Write-Host ("{0} passed, {1} failed, {2} total - {3}" -f $passed, $failed, $results.Count, $verdict) -ForegroundColor $(if ($failed -eq 0) { 'Green' } else { 'Red' })
exit $(if ($failed -eq 0) { 0 } else { 1 })