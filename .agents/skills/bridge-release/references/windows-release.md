# Windows bundle

- Link to VB-Audio for the separate VB-CABLE download and installation. Release archives contain the Bridge executables, docs, dependency notices, and the checked-in example profile.
- Use the Windows x64 MSVC toolchain. Attach the generated bundle and checksum as GitHub Release assets. Confirm the repository destination, visibility, and project license before publication.
- On a machine with VB-CABLE, choose the same capture device in Soundboard and in the receiving app. Refresh after driver changes. Send the test tone and observe the receiving app’s input meter.
- Check the missing-driver state separately. The app should expose the vendor link and keep Soundboard paused until a supported input is selected.
