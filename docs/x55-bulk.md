# X-55 MI_01 investigation

## Baseline with both Saitek bulk drivers

The connected stick and throttle exposed enabled device paths under the class
`{826DEB61-89E1-4CBD-94A7-02460B85772F}`. Both INF files declare this GUID.
The Rust probe uses Windows Configuration Manager with the present-only flag,
checks the USB vendor, product, interface number and class, and opens a dedicated
shared read-only handle with overlapped I/O. It runs separately from the GUI.

| Controller | Hardware ID | Service | Open | One passive 64-byte read |
|---|---|---|---|---|
| Stick | 0738:2215 MI_01 | Said2215 | Passed | Pending for 300 ms, cancelled cleanly |
| Throttle | 0738:A215 MI_01 | Saida215 | Passed | Pending for 300 ms, cancelled cleanly |

The descriptor inspection found 64-byte bulk endpoints 0x83 IN and 0x04 OUT
on each device. The driver accepted a pending read. No payload arrived.
These results do not establish whether the drivers accept output, whether
firmware acknowledges a transfer, or what survives power loss.

## Reproduce

Close any other bulk client first. A passive read can consume an incoming
packet if another application initiates a transfer. Run only the first command
for a handle check. Neither command sends a control command or bulk output.

```text
cargo run --offline --locked -p rhino-input --example bulk_probe
cargo run --offline --locked -p rhino-input --example bulk_probe -- --listen
```

The second command submits a single input read per device. A timeout requests
cancellation and waits for completion before freeing the buffer. Cancellation
can extend the wait beyond 300 ms. See [Microsoft's CancelIoEx documentation](https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-cancelioex).
The release probe imports Windows APIs and the Microsoft runtime. It does
not require the vendor assemblies, PowerShell or WinUSB. The installed
Saitek kernel drivers still provide these device paths.

## Protocol evidence from static inspection

The following describes the installed vendor implementation. It is not a
USB capture. No vendor uploader was run.

1. The Rhino axis manager generates a response table, issues a control feature
   request on MI_02 (report 11, operation 3, 16-bit big-endian axis usage)
   and starts the bulk worker if the control call succeeds.
2. The data endpoint worker uses a default 64-byte limit. It passes consecutive
   table bytes to the normal Windows file write path and advances by the
   completed byte count. No per-chunk header, trailer or extra zero-length
   application write was evident. There is no separate MI_01 acknowledgement
   read visible in this upload loop. USB-level behaviour remains unverified.
3. The completion handler uses MI_02 again for operation 4, followed by
   operation 1 with serialized curve settings. The serializer reserves 59 bytes,
   with a four-byte HID identifier and eleven bytes for X saturation, Y
   saturation, dead band, curvature, curve type and center. A host completion
   callback is insufficient evidence of device acceptance or persistence.
4. Operation 2 reads the curve settings over MI_02. It does not return the
   complete response table.

## Offline packet checks

All nine regenerated tables matched the SHA-256 hashes of the previous offline
artifacts. These were generated from the same measured settings. No comparison
to a captured vendor bulk stream has been made.

| Axis group | Bytes per axis | Full chunks per axis |
|---|---:|---:|
| Stick X, Y | 131072 | 2048 |
| Stick twist | 8192 | 128 |
| Left and right throttle | 2048 | 32 |
| Z, Rx, Ry, Rz | 256 | 4 |

Total for nine axes is 275456 bytes in 4304 chunks. The offline validator
rejects truncated or oversized tables and exposes fixed-size slices. No
hardware writer is attached. Keep the existing driver binding for further
investigation. An existing capture of a known vendor transfer would allow an
independent check of the payload and timing without triggering a new upload.

## Completion and persistence

Static inspection of the installed Mad Catz assemblies found three distinct
stages. Keep them separate when interpreting a trace.

* `DataBulkEndpointDevice.Thread_UploadData` uses overlapped Windows file
  writes with a default four-second write timeout. A completed byte count
  tells us how far the host advanced. The driver or firmware may handle
  further handshakes internally.
* `AxisCurveManager.Event_Bulk_UploadFinished` discards the return codes
  from both final feature calls before firing the upload callback. The
  initial operation 3 checks for zero status. The HID wrapper calls
  `HidD_SetFeature` with report padding and a default 20 ms delay.
  The delay alone provides no acknowledgement.
* In `ProFlightCombat.Rhino.dll`, the response curve editor's
  `ResponseCurveMediator.Event_AxesManager_UploadFinished` sends the
  two-byte logical feature [1, 1] on the control interface. This matches
  `FeatureIds.SaveToEepromPacket`. The editor ignores its return value
  and updates its stored UI values. The recalibration callback only signals
  completion. The legacy Rhino script invokes the axis manager directly
  and has no explicit editor save step.

No existing capture was available to verify wire timing, firmware status or
nonvolatile storage. A future persistence test would need a known distinct
setting and a comparison after complete USB power loss, before any app can
restore settings. Even matching settings would leave table contents unproven.
The current investigation sends no upload or save requests.

## Offline trace checker

Run `cargo run --locked --offline -p rhino-core --example check_upload -- aux_z aux_z.bin trace.json`.
Provide one JSON array for one device and axis, using decimal bytes.
Use the following normalized events in order.

1. `{"feature":{"prefix":[11,3,0,50],"status":0}}` for auxiliary Z.
   Substitute the correct usage for another axis.
2. One `{"bulk":[0,1,2]}` per successful file completion, including only
   completed bytes. The example shows three bytes. Supply the entire stream
   across events in order, with one to 64 bytes per event.
3. Feature events with prefixes [11,4,0,50] and [11,1,0,50] for auxiliary Z,
   substituting the same usage as in step 1. Then the JSON string
   `"upload_finished"`. Optionally include a final feature with prefix [1,1].

Use observed API statuses only. Unknown statuses cannot be treated as zero.
The checker compares the payload against a supplied table and validates
host ordering. It does not decode raw USB captures, verify omitted settings
fields, identify the originating device or infer firmware acknowledgements.
The included test uses synthetic events.

Append `--no-save` to reject any explicit [1,1] request, even a failed one,
and require all four prefix bytes for each operation. Without this option the
checker still accepts legacy two-byte prefixes for the last two operations.
Passing the check only covers the supplied events. An incomplete trace or a
firmware-initiated save would not be detected.

## Can an upload affect live input without an explicit save?

The strongest evidence comes from the installed X-55 stick recalibration
routine. In the controller module, `StickSettings.Event_RecalibrateButton_Click`
creates a `RecalibrationWindow`. This window constructs its own
`AxisCurveManager` and subscribes its own completion handler.
`Thread_Calibration` uploads initial curves, attaches `AxisSampler` to
`RhinoDevice.HidReportData` for 2000 ms, sets each measured center and
uploads the user's adjusted curves. The window waits for upload completion.
`StickSettings.Event_AxisCalibrated` updates the UI. No explicit save was
found in that path. In contrast the normal editor's completion handler sends
[1,1]. This suggests a new table takes effect before a separate save request.
It does not prove RAM-only storage or identical throttle behavior.

Run `cargo run --locked --offline -p rhino-input --example curve_interfaces`
to inspect HID capabilities using metadata-only handles and check for the
Rhino WinUSB binding. The initial test reported the following on both devices.

* MI_00 exposes input only, 10 bytes on the stick and 13 on the throttle.
* MI_02 exposes 64-byte input, no output report, and feature IDs 1, 8, 9
  and 11. Feature 11 has 63 one-byte values plus its report ID.
  The generic library's separate DeadBanding feature 10 is absent.
* MI_01 is the only bulk interface. Both initially used Saitek drivers.
  The Windows HID transport on MI_02 also has vendor HID child drivers
  installed here. A Microsoft-only setup needs independent verification.

Saitek.Devices.dll version 7.0.55.13 names operation 5 of feature 11
`UpdateTableSetFeature`. This is a potential HID-only route. The X-55
uploader uses operations 1 through 4 and bulk data. The 5 in
`AxisCurveManager.ProcessNewHidData` is a deserialization offset.
No X-55 sender, packet layout, capability indication or completion response
for operation 5 was found. The presence of feature 11 cannot establish support
for any specific subcommand. Do not guess the format or probe it with writes.
See the [v2 command 5 investigation and offline capture reader](x55-hid-command-5.md).

### Decision for a Windows-only release

Keep game input independent of configuration. The documented
[Microsoft WinUSB device-class procedure](https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/winusb-installation)
can use the Windows driver if offered. It still requires manual driver selection
and interface GUID registration, and may need repeating after a port change.
If the class is unavailable Microsoft describes a custom INF instead.
Neither controller advertises automatic binding. The stick-only test below
used a per-device association and interface registration.

The next safe evidence for a zero-setup path would be a matching firmware
specification or existing trace of an X-55 HID-only upload. A future authorized
hardware experiment should use a spare device, a known recoverable baseline
and a controlled repeatable input. Measure MI_00 before the change, while the
candidate table is active, after closing the uploader and after complete power
loss without any profile software running. Compare actual output at center,
inside and outside the proposed band and at endpoints. Persistence or failure to
restore the baseline rules out shipping that method as temporary.

## Portable Windows build

From an x64 MSVC Rust environment in cmd.exe run

```bat
set "RUSTFLAGS=-C target-feature=+crt-static"
cargo build --release --locked --offline --target x86_64-pc-windows-msvc --target-dir target/portable -p rhino-app -p rhino-gui --no-default-features
```

Copy both executables from `target/portable/x86_64-pc-windows-msvc/release`
into a new writable directory. Run `rhino.exe profiles --write profiles.json`
there only for a new profile. The offline build requires cached crates.
Users running the binaries do not need Rust.

Both MI_00 interfaces used Microsoft HID on the test PC. MI_02 had a generic
HID candidate but was tested with the existing vendor bindings. MI_01 on
both devices advertised vendor class FF/00/00 with no MS_COMP_WINUSB ID.
Only vendor packages matched locally. See [Microsoft's automatic WinUSB installation requirements](https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/automatic-installation-of-winusb).
The portable build cannot supply a missing bulk driver. Test clean Windows
separately before promising control features there.

## WinUSB diagnostic and stick test

The [power-cycle check](x55-persistence.md) uses MI_02 only. The original
editor's SendReceiveAxisDataStore also issues operation 2. Its upload path
separately calls the bulk worker. No HID-only table transport was identified.

The experimental probe reserves interface GUID
`{1826518b-e8a1-4072-93f1-15b424bd39f5}` for a WinUSB binding to
`USB\VID_0738&PID_2215&MI_01` and `USB\VID_0738&PID_A215&MI_01` only.
The parent composite device, MI_00 and MI_02 must remain separate.
No driver package or registration is included. A different WinUSB GUID
will not be detected. See [Microsoft's WinUSB installation guide](https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/winusb-installation).

Run `cargo run --offline --locked -p rhino-input --example winusb_probe`.
The probe opens only matching paths with shared read/write access and uses
[WinUsb_Initialize](https://learn.microsoft.com/en-us/windows/win32/api/winusb/nf-winusb-winusb_initialize)
to inspect descriptors. It checks the device VID/PID, interface 1, alternate
0, FF/00/00 and both expected 64-byte bulk pipes. The default mode performs
no pipe transfers. A read-only handle opened but initialization failed
with Windows error 5. The first attempt automatically restored and verified
the original Saitek driver and removed the test GUID from Device Parameters.

The retry with read/write handle access succeeded on the stick without
rebooting. The unprivileged Rust probe found bulk IN 83 and OUT 04.
No data was written. The throttle stayed on Saitek. Both MI_00 controllers
delivered input before and after reopening their handles. Both MI_02 HID
feature lists matched baseline. This does not verify curve uploads.

With other bulk clients closed, append `-- --listen stick` to request one
64-byte [WinUsb_ReadPipe](https://learn.microsoft.com/en-us/windows/win32/api/winusb/nf-winusb-winusb_readpipe)
on endpoint 83. This sets a 300 ms host timeout on the private handle.
On the test stick the result was `Idle` and reopening the device succeeded.
An idle read confirms no payload arrived, not that the firmware acknowledged
a transfer. This optional read can consume a pending response.

## V2 WinUSB dry run

The attached X-55 devices reported the following USB device release
numbers. These identify test hardware, not verified firmware builds.

| Controller | VID and PID | bcdDevice | MI_01 service |
|---|---|---|---|
| Stick | 0738:2215 | 0057 | WinUSB (originally Said2215) |
| Throttle | 0738:A215 | 0077 | Saida215 |

The read-only `usb_info` example confirmed both devices expose MI_01
bulk OUT 04 and IN 83 at 64 bytes each. Windows has winusb.sys, winusb.dll
and winusb.inf installed. Neither device advertises MS_COMP_WINUSB.
The other interfaces must remain independent. An MI_01 binding cannot
establish that MI_02 control access works without the vendor HID child driver.

The [x64 template](../drivers/winusb/rhino-bulk.inf.in) describes a possible
optional association of those two MI_01 IDs with Microsoft's in-box WinUSB
driver. It registers the same GUID as the read-only Rust probe and includes
no driver binary. It is intentionally inactive. The stick test used the
Windows in-box INF directly, independently of this template. A release would need a version, WDK
validation and a signed catalog following [Microsoft's WinUSB installation guide](https://learn.microsoft.com/en-us/windows-hardware/drivers/usbcon/winusb-installation).
The Rust test checks the two IDs and GUID only, not Windows installability.
No X56 driver package should be used on X-55 hardware.

The Rust `CurvePlan` models one axis as feature 11 operation 3, the
lookup table in 64-byte bulk chunks, then operations 4 and 1.
There is no command 5 or explicit EEPROM save. The planner has no device I/O. The GUI uses the separate writer described below. It rejects settings that cannot round-trip at the device's
precision. The host-side dry run compares every bulk byte to an existing
reference file and checks the command headers and order.

```text
cargo run --offline --locked -p rhino-core --example check_upload -- --plan stick_x hid-stick_x.json stick_x.bin
```

Nine baseline and nine modified settings sets matched previously generated
offline tables. These are regression checks, not captured USB transfers.
Previously generated data and the new plan use the same table algorithm.

## Native device curves in v2

Run `cargo run --offline --locked -p rhino-input --example curve_check` to read all nine supported axes and build their tables without uploading. The two mini-stick axes have no known table format.

In **Device curves**, read and export work with HID control alone. The GUI enables Apply for USB releases 0057 (stick) and 0077 (throttle) when the following checks pass.

* Windows exposes a single matching MI_02 and a single MI_01 with the Rhino WinUSB interface GUID documented above.
* Both resolve to the same physical USB parent. The device descriptor, interface number, alternate setting, class and bulk endpoints match.
* WinUSB opens exclusively with a bounded transfer timeout. Each controller qualifies separately. Rhino does not bind or replace drivers.

A confirmed apply reopens the same pair and compares two fresh 64-byte settings reports against the editor snapshot. The backup contains that report, decoded settings and a table regenerated from those settings. We cannot read the original table bytes. Backup failure stops the upload.

The writer sends HID report 11 operation 3, the complete table in 64-byte writes on bulk OUT 04, then HID operations 4 and 1. Each control step waits 30 ms. After settling for 200 ms, Rhino requests two matching settings reports 180 ms apart. These verify the parameters, not every table byte. A failed transfer or verification triggers one attempt to restore the prior response using the same open handles. If restoration fails, check the axis and use **Load last backup** on the same USB port. Review and confirm before playing. No command 5 or explicit EEPROM save is sent.

The original live trial changed only stick X from 0% to 6% dead zone and restored it. Stationary HID X ranged from 32276 to 32306 before, held at 32767 during, and ranged from 32279 to 32311 after. The calibrated Windows joystick reading held at 34264 during the trial. Windows had a separate X calibration center of 31198. Calibration can change what applications see after hardware processing. Rhino leaves it untouched. The other axes have simulated transfer coverage. Live writes on those axes, power-cycle persistence, clean Windows setup and game behavior remain unverified.
