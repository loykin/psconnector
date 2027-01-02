# What each system has

Written from `platform/features.rs`; don't edit it here. "Not needed" is settled; "missing" is work
to do, with what happens until then. Rules: [platform playbook](../playbooks/platform.md).

| Feature | macOS | Windows |
|---|---|---|
| Hardware video decoding | yes | yes |
| AI upscaling while decoding | yes | **missing**: the window's upscalers only |
| Priority for the decode thread | yes | **missing**: the system's default priority |
| Frames drawn without a copy | yes | yes |
| HDR on the display | yes | yes |
| The system's own window upscaler | yes | **missing**: FSR only |
| Even frames in full screen | yes | not needed: the wait is in how macOS shows Metal frames |
| Measuring when frames reach the screen | yes | **missing**: measured up to the drawing |
| Pointer hidden when full screen starts | yes | **missing**: not tried: it may stay until it moves |
| Text recognition for macros and MCP | yes | **missing**: reading text fails with a message |
| Guide page inside the window | yes | yes |
| Editing shortcuts in the guide page | yes | not needed: WebView2 handles them |
| Google's page for a computer | yes | yes |
| Korean typing after a page or a layout change | yes | not needed: the cause is in how macOS connects input |
| Sign-in window | yes | yes |
| Folder dialog | yes | yes |
| Advice on the network permission | yes | not needed: there is no such permission |
| Permission to read a controller that is a keyboard too | yes | not needed: there is no such permission |
| Xbox Elite paddles over Bluetooth | yes | yes |
| Deleted recordings and notes go to the trash | yes | yes |
| Log file when started without a terminal | yes | yes |
| Stopping a macro lets it clean up | yes | **missing**: the macro is ended at once |
| Switch 2 Pro Controller on a cable | yes | yes |
| Touchpad click on a pad without a driver | yes | **missing**: made, but not tried on a pad yet |
