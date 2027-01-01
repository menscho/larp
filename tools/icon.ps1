# Package the original transparent language mark as a multi-resolution Windows icon.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$root = Split-Path -Parent $PSScriptRoot
$source = [Drawing.Image]::FromFile((Join-Path $root 'assets/larp.png'))
$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256
$icon = [IO.BinaryWriter]::new([IO.File]::Create((Join-Path $root 'assets/larp.ico')))
try {
    $icon.Write([uint16]0)
    $icon.Write([uint16]1)
    $icon.Write([uint16]$sizes.Count)
    $offset = 6 + 16 * $sizes.Count
    foreach ($side in $sizes) {
        $bitmap = [Drawing.Bitmap]::new($side,$side)
        $canvas = [Drawing.Graphics]::FromImage($bitmap)
        $canvas.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $canvas.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $canvas.DrawImage($source,0,0,$side,$side)
        $canvas.Dispose()
        $png = [IO.MemoryStream]::new()
        $bitmap.Save($png,[Drawing.Imaging.ImageFormat]::Png)
        $bitmap.Dispose()
        $icon.Write([byte]($side % 256))
        $icon.Write([byte]($side % 256))
        $icon.Write([uint16]0)
        $icon.Write([uint16]1)
        $icon.Write([uint16]32)
        $icon.Write([uint32]$png.Length)
        $icon.Write([uint32]$offset)
        $record = $icon.BaseStream.Position
        $icon.BaseStream.Position = $offset
        $icon.Write($png.ToArray())
        $offset += $png.Length
        $icon.BaseStream.Position = $record
        if ($side -eq 128) {
            [IO.File]::WriteAllBytes((Join-Path $root 'editors/vscode/larp.png'),$png.ToArray())
        }
        $png.Dispose()
    }
} finally {
    $icon.Dispose()
    $source.Dispose()
}
