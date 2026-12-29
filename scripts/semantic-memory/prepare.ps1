#Requires -Version 7.0
# Explicit one-time setup, separate from both the app and cargo. No profile is read.
[CmdletBinding(DefaultParameterSetName='Verify')]
param(
    [Parameter(Mandatory)][string]$Folder,
    [Parameter(Mandatory, ParameterSetName='Network')][switch]$Download,
    [Parameter(Mandatory, ParameterSetName='Local')][string]$Source,
    [Parameter(Mandatory, ParameterSetName='Local')][string]$Zip
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$base = 'https://huggingface.co/sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2/resolve/e8f8c211226b894fcb81acc59f3b34ba3efd5f42'
$runtime = 'https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-win-x64-1.32.0.zip'
$hashes = [ordered]@{
    'minilm.onnx' = '783fea82d71a58179b830a4dbd2d58447e640609e98eedf9ffa12622d375a672'
    'sentencepiece.bpe.model' = 'cfc8146abe2a0488e9e2a0c56de7952f7c11ab059eca145a0a727afce0db2865'
    'onnxruntime.dll' = '348c3d29d6995eee37e3451825eaddb7ea7400be3afda6ca2286b12bc775f042'
    'LICENSE' = 'c250d6278f0b47a6439fb7592b08b58a55eb9f535aa49a1db63211c3f982b674'
    'ThirdPartyNotices.txt' = 'bf8073fd6a112ac2a656bb60799652127e881689e51d37ad20df446cd5188b2d'
}
function Confirm-AntonEncoderFile([string]$File, [string]$Expected) {
    if (![IO.File]::Exists($File)) { throw "Missing $File" }
    if ((Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash -ine $Expected) {
        throw "Unexpected SHA-256 for $File"
    }
}
$target = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Folder)
if ($PSCmdlet.ParameterSetName -eq 'Verify') {
    foreach ($entry in $hashes.GetEnumerator()) {
        Confirm-AntonEncoderFile (Join-Path $target $entry.Key) $entry.Value
    }
    "Verified $target"
    return
}
if (Test-Path -LiteralPath $target) { throw "Folder already exists. Verify it or choose a new one." }
$parent = [IO.Path]::GetDirectoryName($target)
if (!$parent -or ![IO.Directory]::Exists($parent)) { throw 'Choose a new folder under an existing directory' }
$stage = Join-Path $parent ('anton-model-' + [guid]::NewGuid().ToString('N'))
$null = [IO.Directory]::CreateDirectory($stage)
try {
    $parts = [ordered]@{'minilm.onnx'='onnx/model_qint8_avx512_vnni.onnx'; 'sentencepiece.bpe.model'='sentencepiece.bpe.model'}
    foreach ($part in $parts.GetEnumerator()) {
        $path = Join-Path $stage $part.Key
        if ($Download) {
            Invoke-WebRequest -Uri "$base/$($part.Value)" -OutFile $path -TimeoutSec 300
        } else {
            Copy-Item -LiteralPath (Join-Path $Source $part.Key) -Destination $path
        }
        Confirm-AntonEncoderFile $path $hashes[$part.Key]
    }
    if ($Download) {
        $Zip = Join-Path $stage 'runtime.zip'
        Invoke-WebRequest -Uri $runtime -OutFile $Zip -TimeoutSec 300
    }
    $archive = (Get-Item -LiteralPath $Zip).FullName
    Confirm-AntonEncoderFile $archive 'aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127'
    $bundle = [IO.Compression.ZipFile]::OpenRead($archive)
    try {
        foreach ($part in @('lib/onnxruntime.dll','LICENSE','ThirdPartyNotices.txt')) {
            $entry = $bundle.GetEntry("onnxruntime-win-x64-1.32.0/$part")
            if (!$entry) { throw "Missing $part in runtime archive" }
            $path = Join-Path $stage $entry.Name
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $path, $false)
            Confirm-AntonEncoderFile $path $hashes[$entry.Name]
        }
    } finally { $bundle.Dispose() }
    if ($Download) { [IO.File]::Delete($Zip) }
    [IO.Directory]::Move($stage, $target)
    "Verified and prepared $target"
} finally {
    if ([IO.Directory]::Exists($stage)) {
        foreach ($name in @($hashes.Keys) + 'runtime.zip') {
            [IO.File]::Delete((Join-Path $stage $name))
        }
        [IO.Directory]::Delete($stage)
    }
}
