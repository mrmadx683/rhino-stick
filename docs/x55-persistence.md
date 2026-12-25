# X-55 power-cycle check

This local diagnostic checks readable settings. It cannot read EEPROM bytes
or the actual lookup tables. No curve upload, LED change, driver installation
or EEPROM save is needed. The snapshot command actively requests data with
HID feature report 11 operation 2 on MI_02. It is not passive USB listening.
The compare command works entirely offline.

## Check existing settings

1. Extract the diagnostic ZIP to a new writable folder. The reference folder
   holds earlier readings from this pair of controllers. Keep it unchanged.
2. Use the same physical stick and throttle throughout. Close games, Rhino GUI,
   the X-55 profiler and any other software that could restore settings.
   Check for automatic startup on the second PC. Leave drivers unchanged.
3. Run **1-before.cmd**. Wait for two consistent readings on all nine axes.
   A failed capture is inconclusive. Use a fresh folder for each attempt.
4. When ready, disconnect both controllers at their individual USB plugs.
   A powered hub can keep them energized when disconnected from its host.
   Leave both without USB power for at least 30 seconds as a practical
   precaution. A Windows restart or device disable alone is insufficient.
5. Prefer a Windows PC with no vendor software or previously installed
   Saitek driver packages. Copy the entire extracted folder including
   **before**. Reconnect both controllers and run **2-after.cmd** before
   opening any other controller software. Record whether Windows supplied
   vendor drivers. If MI_02 is unavailable, stop and keep the original data.
6. Compare the results with the pre-disconnect readings. The earlier reference
   has stick X center 34125. A matching distinctive value supports retention.
   Default settings can match even after a reset. A changed value is evidence
   of a difference, not by itself proof of defective EEPROM.

The checker does not verify serial numbers or power loss. A same-PC repeat
is weaker evidence if a background service can reapply settings. To establish
whether a newly uploaded curve persists, a later authorized test would need
a distinct reversible change, comparison before and after a save and cold
start, and measured game-axis behavior at repeatable lever positions.
Matching settings alone cannot establish that the table was retained.

## Manual commands

```bat
rhino.exe curve-snapshot before
rhino.exe curve-compare reference before
rhino.exe curve-snapshot after
rhino.exe curve-compare before after
```

Run the last two commands only after the power cycle. Comparison requires
all nine settings files and returns a nonzero exit code for differences or
invalid input. It never opens a controller.
