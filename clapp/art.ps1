# Draws the clapp's icon and banner (assets/icon.png, assets/banner.png). Run it again after changing the drawing.
Add-Type -AssemblyName System.Drawing
$assets = Join-Path $PSScriptRoot 'assets'
[void][IO.Directory]::CreateDirectory($assets)

function New-Color([string]$hex, [int]$alpha = 255) { [Drawing.Color]::FromArgb($alpha, [Drawing.ColorTranslator]::FromHtml($hex)) }

function New-RoundRect([single]$x, [single]$y, [single]$w, [single]$h, [single]$r) {
    $p = New-Object Drawing.Drawing2D.GraphicsPath
    $d = 2 * $r
    $p.AddArc($x, $y, $d, $d, 180, 90); $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90); $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure(); , $p
}

function Add-Shape($g, $path, $color) { $b = New-Object Drawing.SolidBrush $color; $g.FillPath($b, $path); $b.Dispose(); $path.Dispose() }

function Add-Disc($g, [single]$x, [single]$y, [single]$r, $color) {
    $b = New-Object Drawing.SolidBrush $color; $g.FillEllipse($b, $x - $r, $y - $r, 2 * $r, 2 * $r); $b.Dispose()
}

# A copper track through the points (x, y pairs) with a plated pad at its far end, and at its start unless that is under a chip.
function Add-Track($g, [single[]]$points, [single]$width, $copper, $hole, [switch]$fromChip) {
    $line = for ($i = 0; $i -lt $points.Count; $i += 2) { New-Object Drawing.PointF $points[$i], $points[$i + 1] }
    $pen = New-Object Drawing.Pen $copper, $width
    $pen.LineJoin = 'Round'; $pen.StartCap = 'Round'; $pen.EndCap = 'Round'
    $g.DrawLines($pen, [Drawing.PointF[]]$line)
    $pen.Dispose()
    $ends = if ($fromChip) { , $line[$line.Count - 1] } else { $line[0], $line[$line.Count - 1] }
    foreach ($end in $ends) {
        Add-Disc $g $end.X $end.Y ($width * 1.25) $copper
        Add-Disc $g $end.X $end.Y ($width * .55) $hole
    }
}

# A chip of side $s with $pins legs on every side, centred at ($cx, $cy).
function Add-Chip($g, [single]$cx, [single]$cy, [single]$s, [int]$pins) {
    $half = $s / 2
    $leg = $s * .13
    $thick = $s / ($pins * 2.3)
    for ($i = 0; $i -lt $pins; $i++) {
        $at = - $half + $s * ($i + .5) / $pins - $thick / 2
        foreach ($r in @(($cx + $at), ($cy - $half - $leg), $thick, $leg), @(($cx + $at), ($cy + $half), $thick, $leg),
                       @(($cx - $half - $leg), ($cy + $at), $leg, $thick), @(($cx + $half), ($cy + $at), $leg, $thick)) {
            Add-Shape $g (New-RoundRect $r[0] $r[1] $r[2] $r[3] ([Math]::Min($r[2], $r[3]) * .3)) (New-Color '#E9EEF2')
        }
    }
    foreach ($i in 8..1) { Add-Shape $g (New-RoundRect ($cx - $half - $i) ($cy - $half + $i * 2) ($s + 2 * $i) ($s + $i) ($s * .1)) (New-Color '#001F14' 12) }
    Add-Shape $g (New-RoundRect ($cx - $half) ($cy - $half) $s $s ($s * .09)) (New-Color '#17212B')
    Add-Disc $g ($cx - $half + $s * .17) ($cy - $half + $s * .17) ($s * .055) (New-Color '#FFC247')
}

function New-Canvas([int]$w, [int]$h) {
    $bmp = New-Object Drawing.Bitmap $w, $h
    $g = [Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'; $g.PixelOffsetMode = 'HighQuality'
    $bmp, $g
}

$copper = New-Color '#FFC247'
$board = New-Color '#0B4A33'

# The icon: a chip on a green board, its tracks running to plated pads.
$bmp, $g = New-Canvas 1024 1024
$back = New-RoundRect 0 0 1024 1024 230
$fill = New-Object Drawing.Drawing2D.LinearGradientBrush (New-Object Drawing.Point 0, 0), (New-Object Drawing.Point 1024, 1024), (New-Color '#178A5C'), (New-Color '#083525')
$g.FillPath($fill, $back)
$g.SetClip($back)
# Four turns of the same three tracks, one for each side of the chip.
foreach ($turn in 0..3) {
    $state = $g.Save()
    $g.TranslateTransform(512, 512); $g.RotateTransform(90 * $turn)
    Add-Track $g @(-86, -190, -86, -310, -200, -424) 34 $copper $board -fromChip
    Add-Track $g @(0, -190, 0, -400) 34 $copper $board -fromChip
    Add-Track $g @(86, -190, 86, -300, 171, -385) 34 $copper $board -fromChip
    $g.Restore($state)
}
Add-Chip $g 512 512 430 5
$g.Dispose(); $bmp.Save((Join-Path $assets 'icon.png')); $bmp.Dispose()

# The banner: quiet on the left, where the launcher writes the name.
$bmp, $g = New-Canvas 3440 512
$fill = New-Object Drawing.Drawing2D.LinearGradientBrush (New-Object Drawing.Point 0, 0), (New-Object Drawing.Point 3500, 0), (New-Color '#06291D'), (New-Color '#178A5C')
$g.FillRectangle($fill, 0, 0, 3440, 512)
$dim = New-Color '#B98B2E'
Add-Track $g @(1420, 420, 1600, 420, 1720, 300, 2150, 300) 16 $dim $board
Add-Track $g @(1500, 120, 1760, 120, 1850, 210, 2150, 210) 16 $copper $board
Add-Track $g @(2250, 215, 2500, 215, 2620, 95, 2780, 95) 18 $copper $board -fromChip
Add-Track $g @(2250, 300, 2560, 300, 2680, 420, 2830, 420) 18 $copper $board -fromChip
Add-Track $g @(2990, 220, 3170, 220, 3260, 130, 3370, 130) 18 $copper $board -fromChip
Add-Track $g @(2990, 360, 3130, 360, 3200, 430, 3340, 430) 16 $dim $board
Add-Track $g @(1800, 455, 2450, 455, 2520, 385) 14 $dim $board
Add-Chip $g 2200 255 250 6
Add-Chip $g 2990 190 170 4
$g.Dispose(); $bmp.Save((Join-Path $assets 'banner.png')); $bmp.Dispose()
