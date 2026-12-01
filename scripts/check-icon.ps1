param([string]$Exe, [string]$Png)
Add-Type -AssemblyName System.Drawing
$i = [System.Drawing.Icon]::ExtractAssociatedIcon($Exe); $b = $i.ToBitmap()
if ($Png) { $b.Save($Png) }
"$($i.Width)x$($i.Height) corner=$($b.GetPixel(0,0)) outline=$($b.GetPixel(2,2))"
