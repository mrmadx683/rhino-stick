param(
    [ValidateSet('Read','Apply')][string]$Action = 'Read',
    [string]$Axis,
    [ValidateRange(0,99.9)][double]$Deadband,
    [ValidateRange(-100,100)][double]$Curvature,
    [ValidateRange(0.1,100)][double]$XSaturation,
    [ValidateRange(0.1,100)][double]$YSaturation,
    [ValidateSet('SCurve','JCurve')][string]$Curve
)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
# Values below follow the X-55 controller plugin's InitializeAxis methods.
$axes = @{
    stick_x = 0x10030,16; stick_y = 0x10031,16; stick_twist = 0x10035,12
    throttle_left = 0x10030,10; throttle_right = 0x10031,10
    aux_z = 0x10032,8; aux_rx = 0x10033,8; aux_ry = 0x10034,8; aux_rz = 0x10035,8
}
if (!$axes.ContainsKey($Axis)) { throw "Unsupported native axis: $Axis" }
$usage, $bits = $axes[$Axis]
$product = if ($Axis.StartsWith('stick_', [StringComparison]::OrdinalIgnoreCase)) { 0x2215 } else { 0xA215 }
if ($Action -eq 'Apply') {
    foreach ($key in 'Deadband','Curvature','XSaturation','YSaturation','Curve') {
        if (!$PSBoundParameters.ContainsKey($key)) { throw "Apply requires -$key" }
    }
    if ([int]($Deadband * 10) -ge [int]($XSaturation * 10)) { throw 'Deadband must be below X saturation.' }
}

function Find-InterfacePath($devices, $number) {
    $matchesFound = @($devices.Devices | Where-Object {
        $_.Vid -eq 0x0738 -and $_.Pid -eq $product -and $_.Interface -eq $number
    })
    if ($matchesFound.Count -ne 1) { throw "Expected one X-55 interface MI_0$number for $Axis. Found $($matchesFound.Count). Check the Saitek drivers." }
    return $matchesFound[0].LinkName
}

# The vendor library dispatches its completion events on the calling thread.
function Wait-RhinoEvent([int]$seconds) {
    $timer = [Windows.Threading.DispatcherTimer]::new()
    $timer.Interval = [TimeSpan]::FromSeconds($seconds)
    $timer.add_Tick({ $state.frame.Continue = $false })
    $timer.Start()
    try { [Windows.Threading.Dispatcher]::PushFrame($state.frame) }
    finally { $timer.Stop() }
}

function Read-RhinoCurve {
    $state.values = $null
    $state.frame = [Windows.Threading.DispatcherFrame]::new()
    # On an unprogrammed axis (observed on Y), the settings payload may
    # contain a zero HID ID. Check the command reply header independently.
    $source = [guid]::NewGuid().ToString()
    Register-ObjectEvent -InputObject $device -EventName HidControlData -SourceIdentifier $source
    try {
        $manager.GetAxisCurveValues($usage)
        Wait-RhinoEvent 3
        if ($state.values -and !$state.values.HidId) {
            $reply = Wait-Event -SourceIdentifier $source -Timeout 1
            $data = $reply.SourceEventArgs.Data
            if ($data.Length -lt 20 -or $data[0] -ne 255 -or $data[1] -ne 11 -or
                $data[2] -ne 2 -or $data[3] -ne 0 -or $data[4] -ne ($usage -band 255)) {
                throw "Unexpected response for $Axis."
            }
            $state.values.HidId = $usage
        }
    } finally {
        Unregister-Event -SourceIdentifier $source
        Remove-Event -SourceIdentifier $source -ErrorAction SilentlyContinue
    }
    if (!$state.values) { throw "No curve received for $Axis." }
    return $state.values
}

function Format-RhinoCurve($values) {
    [ordered]@{
        deadband = $values.Deadband / 10
        curvature = ($values.Curvature - 500) / 5
        x_saturation = $values.XSaturation / 10
        y_saturation = $values.YSaturation / 10
        curve = $values.Curve.ToString()
        center = $values.CenterIndex
    } | ConvertTo-Json -Compress
}

function Write-RhinoCurve($current) {
    # Keep the original HID usage and calibrated center. The vendor stores
    # percentages in tenths and maps bipolar curvature onto 0..1000.
    $target = $current.Clone()
    $target.Curve = $Curve
    $target.XSaturation = [int]($XSaturation * 10)
    $target.YSaturation = [int]($YSaturation * 10)
    $target.Curvature = [int](500 + $Curvature * 5)
    $target.Deadband = [int]($Deadband * 10)
    if ($current.EqualTo($target)) { return $current }

    # Fail before writing to the device if the previous settings cannot be saved.
    $backupDir = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) 'Rhino\Backups'
    [void][IO.Directory]::CreateDirectory($backupDir)
    $filename = '{0:yyyyMMdd-HHmmss-fffffff}Z-{1}.json' -f [DateTime]::UtcNow,$Axis
    [IO.File]::WriteAllText((Join-Path $backupDir $filename),(Format-RhinoCurve $current))

    $state.frame = [Windows.Threading.DispatcherFrame]::new()
    $manager.add_UploadFailed({
        param($sender,$eventArgs)
        $state.failure = $eventArgs.GetException().Message
        $state.frame.Continue = $false
    })
    $manager.add_UploadFinished({
        $state.uploaded = $true
        $state.frame.Continue = $false
    })
    $manager.UploadAxisResponseCurve($usage, $bits, $target)
    Wait-RhinoEvent 15
    if ($state.failure) { throw "Upload failed: $($state.failure)" }
    if (!$state.uploaded) { throw "Timed out uploading $Axis. Read the device again before retrying." }
    $readback = Read-RhinoCurve
    if (!$readback.EqualTo($target)) { throw "Readback mismatch for $Axis. Read the device again before retrying." }
    return $readback
}

$folder = Join-Path $env:ProgramFiles 'Mad Catz\X-55 Rhino'
Add-Type -AssemblyName WindowsBase
foreach ($name in 'Saitek.Devices','Saitek.WPF_ControlLib','ProFlightCombat','ProFlightCombat.Rhino') {
    [void][Reflection.Assembly]::LoadFrom((Join-Path $folder "$name.dll"))
}
$mutex = [Threading.Mutex]::new($false,"Local\RhinoCurve-$product")
$locked = $false
$hid = $bulk = $control = $device = $null
try {
    try { $locked = $mutex.WaitOne(0) }
    catch [Threading.AbandonedMutexException] { $locked = $true }
    if (!$locked) { throw 'Another Rhino curve operation is in progress.' }
    $hid = [Saitek.Devices.DeviceList]::new([Saitek.Devices.HidDevice]::InterfaceGuid)
    $bulk = [Saitek.Devices.DeviceList]::new([guid]'826deb61-89e1-4cbd-94a7-02460b85772f')
    $device = [ProFlightCombat.Rhino.Devices.RhinoDevice]::new(0x0738,$product)
    $device.Features = [Activator]::CreateInstance($device.GetType().GetProperty('Features').PropertyType)
    $hid.EnumerateExistingDevices()
    $bulk.EnumerateExistingDevices()
    $control = [Saitek.Devices.HidDevice]::new((Find-InterfacePath $hid 2))
    $inputDevice = [Saitek.Devices.HidDevice]::new((Find-InterfacePath $hid 0))
    $endpoint = [Saitek.Devices.BulkDevice.DataBulkEndpointDevice]::new((Find-InterfacePath $bulk 1))
    if (!$device.AddControl($control) -or !$device.AddHidReport($inputDevice) -or !$device.AddBulk($endpoint)) {
        throw 'Unable to open the X-55. Close the original profiler and retry.'
    }
    $state = @{}
    $manager = [ProFlightCombat.Rhino.AxisCurveManager]::new($device)
    $manager.add_AxisDataReceived({
        param($sender,$eventArgs)
        if ($eventArgs.Values.HidId -eq $usage -or !$eventArgs.Values.HidId) {
            $state.values = $eventArgs.Values
            $state.frame.Continue = $false
        }
    })
    $values = Read-RhinoCurve
    if ($Action -eq 'Apply') { $values = Write-RhinoCurve $values }
    Format-RhinoCurve $values
} finally {
    if ($device) { $device.Dispose() }
    if ($control) { $control.Dispose() }
    if ($hid) { $hid.Dispose() }
    if ($bulk) { $bulk.Dispose() }
    if ($locked) { $mutex.ReleaseMutex() }
    $mutex.Dispose()
}
