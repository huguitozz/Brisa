$ErrorActionPreference = 'Stop'
$base = 'https://raw.githubusercontent.com/huguitozz/Brisa/main/downloads/v1.6.10/chunks'
$file = 'Brisa-Instalar-x64.exe'
$expected = 'a5f5dbe11ae8dfca081d6307edce38e8d63902916c70f700335a6bb3246873cc'
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    $out = Join-Path $tmp $file
    $stream = [System.IO.File]::Create($out)
    try {
        foreach ($part in @('00','01','02')) {
            Write-Host "Descargando Brisa 1.6.10: parte $part..."
            $p = Join-Path $tmp "part$part"
            Invoke-WebRequest -UseBasicParsing -Uri "$base/$file.part$part" -OutFile $p
            $inputStream = [System.IO.File]::OpenRead($p)
            try { $inputStream.CopyTo($stream) } finally { $inputStream.Dispose() }
        }
    } finally { $stream.Dispose() }
    if ((Get-FileHash -Algorithm SHA256 $out).Hash -ne $expected) {
        throw 'SHA-256 incorrecto: descarga no valida'
    }
    Copy-Item $out (Join-Path (Get-Location) $file) -Force
    Write-Host "Descarga verificada. Abre $file para instalar Brisa."
} finally { Remove-Item -Recurse -Force $tmp }
