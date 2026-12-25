# X-55 HID curve investigation on v2

## Findings

The X-55 stick and throttle both advertise HID feature report 11 on MI_02.
Each report has one ID byte and 63 data bytes. HID descriptors do not
list supported operations inside the report. The separate DeadBanding
report 10 from the shared library is absent on both devices.

| Evidence inspected | Actual table upload path |
| --- | --- |
| X-55 7.0.55.13 installed assemblies and local source archive | HID operation 3, bulk transfer on MI_01, HID operations 4 and 1 |
| [Logitech X56 software 8.0.213.0](https://support.logi.com/hc/en-ch/articles/360025130474-X56-Space-Flight-H-O-T-A-S-Software), x86 | Same sequence with WinUSB providing the bulk transfer |

The source archive matches the installed X-55 version, so it is supporting
evidence for one implementation. The X56 is a different product. Its INF
targets different hardware IDs and must not be installed on an X-55.
The X56 package inspected offline had SHA-256
`27B6742D920CDD5608F069918DD74F204F8E3E1C0BD08D18CE77B3C082D892EE`.

Both shared libraries define `AxisResponseCurveCommands.UpdateTableSetFeature`
as 5. Neither inspected Rhino uploader uses it. In both implementations,
`AxisCurveManager.ProcessNewHidData` checks for 11, then passes 5 to the
curve decoder as the byte offset into a reply. That is unrelated to sending
operation 5. The X56 bulk worker calls a Windows USB pipe writer.

In both versions the normal response editor explicitly sends the same
logical save request [1,1] after the upload callback. Both bulk workers
default to 64-byte chunks. This establishes shared host conventions only.
EEPROM layout, automatic writes, firmware compatibility and command 5
handling remain unknown. [The WinUSB plan](x55-bulk.md#v2-winusb-dry-run)
does not require command 5.

Even the smallest existing table is 256 bytes. A full table sent over
report 11 would require multiple reports or a different representation.
We have no confirmed framing, sequence numbers, acknowledgements or
persistence behavior for operation 5. Do not derive an upload format from
the name. Skipping the explicit EEPROM save cannot guarantee volatility.
See [the recalibration findings](x55-bulk.md) for the separate question of
whether applying a table affects live input before an explicit save.

## Examine an existing capture offline

The Rust example reads a local file only. It has no USB access, capture
driver, vendor dependency or output path to a controller. It is separate
from the standalone game application. Avoid sharing full USB captures,
which may include unrelated device traffic.

Use an existing [USBPcap 1.5+ capture](https://desowin.org/usbpcap/captureformat.html)
with complete packets. Choose a time span with a single device at the
selected bus and address. Verify the device descriptor in the capture
first (0738:2215 stick or 0738:A215 throttle). USB addresses may change
or be reused. The tool pairs standard device descriptor requests with
successful responses and reports the product and USB device release
number. It rejects other product IDs and conflicting revisions. It flags
command 5 candidates seen before identification. A file beginning after
enumeration can be useful but cannot establish identity on its own.

For example, for bus 1 and device address 7 run

```text
cargo run --locked --offline -p rhino-core --example hid_trace -- capture.pcapng 1 7
```

The standalone diagnostic accepts the same three arguments. It supports
little-endian classic pcap or single-section pcapng with enhanced packet
blocks and one USBPcap interface, link type 249. Individual records are
limited to 16 MiB. An error invalidates partial output.

It counts host HID SET_REPORT feature requests on interface 2 and groups
report 11 by operation. It prints up to four candidate prefixes and pairs
operation 5 submissions with USB completion statuses using request IDs.
It also counts bulk OUT bytes on endpoint 04 and explicit save requests.
The counts cover the entire selected interval, not a single transaction.

* An operation 5 match is evidence of an attempted command only.
* A successful USB completion cannot establish firmware acceptance.
* A capture without operation 5 cannot disprove support.
* A credible HID-only demonstration would need a known curve change on
  an X-55, complete traffic with no bulk upload, and independently measured
  MI_00 output before and after. Temporary behavior additionally requires
  verifying the baseline after complete power loss without a host restore.

Synthetic tests cover framing, wrong interfaces and addresses, unrelated
packets, explicit saves, unsuccessful or unmatched completions and truncated
records. No genuine X-55 operation 5 transfer has been identified.

## What would establish support?

1. Obtain firmware documentation for a matching revision, or identify a
   successful operation 5 transaction in a complete X-55 capture.
   Record the exact model, revision, feature payloads and their ordering.
   Never infer a packet format by guessing commands on a user's hardware.
2. Separate command 5 from the bulk path. The relevant interval must show
   reproducible changes to MI_00 when the HID-only operation is applied,
   without a parallel bulk transfer or host-side remapping. An effect
   observed only after a bulk upload leaves command 5 unproven.
3. In a separately authorized experiment on recoverable hardware, compare
   MI_00 at repeatable physical positions before and after a known change.
   Close the uploader, remove USB power completely and test again without
   any auto-restore software. Check both the center band and off-center
   response. Device readback alone is insufficient. Repeat separately for
   stick and throttle. Do not call a change temporary unless it reverts.
