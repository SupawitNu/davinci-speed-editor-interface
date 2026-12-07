# Speed Editor Bridge

แอป Rust + GPUI สำหรับใช้ DaVinci Resolve Speed Editor ผ่าน USB บน Windows มีหน้าต่างตั้งโปรแกรม ปุ่ม และความไววงล้อแยกตามโปรไฟล์

## เปิดหน้าต่างตั้งค่า

```powershell
cargo build --release --locked
.\target\release\speed-editor-gui.exe
```

1. เลือกโปรไฟล์จาก **Programs & profiles** หรือกด **Add program** เพื่อเลือกไฟล์ `.exe` ของโปรแกรมอื่น ใช้ **Duplicate profile** เพื่อเก็บชุดปุ่มและความไวอีกชุดสำหรับโปรแกรมเดียวกัน
2. เลือกปุ่ม Speed Editor จากรายการ หรือกด **Learn** แล้วกดปุ่มบนตัวเครื่อง สำหรับโปรไฟล์คีย์ลัด ให้คลิกช่องคีย์ลัดแล้วกดปุ่มบนคีย์บอร์ด
3. ใช้ **Sensitivity** และ **Reverse direction** เพื่อปรับวงล้อ กด **Save profiles** เพื่อเก็บค่าใน `%LOCALAPPDATA%\Speed Editor Bridge\profiles.json`
4. กด **Start control** สำหรับ FilmCraft และ LightCraft ปุ่มนี้จะเปิดโปรแกรมพร้อม Control API หากเปิดโปรแกรมเองอยู่ ให้บันทึกงานและปิดหน้าต่างนั้นก่อน ส่วนโปรไฟล์คีย์ลัดจะทำงานเมื่อหน้าต่างของแอปเป้าหมายอยู่หน้าสุด

| เทมเพลต | ปุ่มตั้งต้น | วงล้อ |
| --- | --- | --- |
| FilmCraft | เล่น/หยุด, In, Out, Add Edit | เดิน playhead เป็นเฟรมผ่าน API |
| LightCraft · Cull | `IN` ทำเครื่องหมาย Pick, ปุ่ม Reject, ล้างธง, ให้ดาว 1–5, สลับ Detail/Grid | ไล่รูปหรือซูม |
| LightCraft · Develop | `IN` ทำ Undo, ปุ่ม Redo และ Detail | Exposure, Contrast, Shadows, Temperature และ Zoom |
| PhotoCraft | Fit on Screen, Undo, เครื่องมือ Move, Brush, Crop และ Zoom | ซูมเข้า/ออก |
| Soundboard | กำหนดไฟล์เสียงให้ `CAM1`–`CAM9`, `STOP/PLAY` หยุดทุกคลิป | ปรับระดับเสียงของ Soundboard |

การเลือกโปรไฟล์อื่นหรือแก้ค่าจะหยุดการส่งคำสั่ง กด **Start control** เพื่อใช้ค่าล่าสุด โหมดหน้าต่างและ CLI ควรใช้ทีละตัวเพื่อให้อุปกรณ์มีเซสชันเดียว

## ใช้วงล้อ LightCraft

เลือก Cull หรือ Develop แล้วกด **Start control** เมื่อ LightCraft อยู่หน้าสุด ให้กด `JOG` เพื่อเปิดเมนูโปรไฟล์ หรือกด `STOP/PLAY` เพื่อเปิดเมนูเครื่องมือ Dial หมุนวงล้อเพื่อเลื่อนตัวเลือกและกดปุ่มเดิมอีกครั้งเพื่อยืนยัน กด `ESC` เพื่อยกเลิก

เมื่อยืนยันโปรไฟล์ bridge จะสลับชุดปุ่มและความไวใน LightCraft หน้าต่างเดิม และจำเครื่องมือ Dial ล่าสุดของแต่ละโปรไฟล์ กด `IN` เพื่อทำ Pick ใน Cull หรือ Undo ใน Develop

แถบมุมหน้าต่างแสดงค่าที่อ่านกลับจาก LightCraft การหมุนปรับค่าต่อเนื่องเป็น Undo หนึ่งครั้งต่อชุด การเลือกโหมด Zoom ใช้กับมุมมอง Detail ส่วนการปรับรูปทำตามการตั้งค่า Auto Sync ของ LightCraft

**Acceleration** เปิดเป็นค่าเริ่มต้นในโปรไฟล์ LightCraft หมุนช้าเพื่อปรับทีละขั้นและหมุนเร็วเพื่อขยับได้ไกลขึ้น เมื่อหยุดหรือกลับทิศ วงล้อจะเริ่มจากความละเอียดปกติ ปรับความไวพื้นฐานด้วย **Sensitivity** และปิด **Acceleration** ได้แยกตามโปรไฟล์ เมนู Profile และ Dial ใช้จังหวะเลื่อนคงที่

## ใช้ Soundboard

1. เปิด **Soundboard** แล้วกด **Download VB-CABLE** เพื่อดาวน์โหลดไดรเวอร์จาก VB-Audio แตก ZIP ที่ดาวน์โหลดมา เปิดตัวติดตั้งด้วยสิทธิ์ผู้ดูแลระบบ แล้วรีสตาร์ต Windows
2. กลับมาที่ Soundboard กด **Refresh** แล้วเลือก `CABLE Output` ในช่อง **Input device** แอปจะแสดง **Ready** เมื่อพบอุปกรณ์ทั้งสองฝั่งของสายเสมือน รองรับ VB-CABLE ปกติ, A–D และ Hi-Fi Cable
3. คลิก **Choose audio file** ที่ปุ่มที่ต้องการ รองรับ WAV, MP3, FLAC และ Ogg Vorbis ใช้ **Duplicate profile** เพื่อทำชุดเสียงเพิ่ม กด **Save profiles** เพื่อจำอุปกรณ์ ตำแหน่งไฟล์ และระดับเสียงของโปรไฟล์

เลือก `CABLE Output` เป็นไมค์ในโปรแกรมปลายทาง แล้วกด **Send test tone** จาก Soundboard เพื่อดูว่ามิเตอร์อินพุตของโปรแกรมนั้นขยับหรือไม่ ใช้ **Windows sound settings** เพื่อเปิดหน้าตั้งค่าเสียงของระบบจาก Bridge

กด **Start control** แล้วกดปุ่มบน Speed Editor เพื่อส่งคลิปไปยังอินพุตที่เลือก ใช้งานได้ขณะเปิดโปรแกรมอื่นอยู่ด้านหน้า แต่ละปุ่มเล่นพร้อมกันได้ และการกดปุ่มเดิมซ้ำจะเริ่มคลิปนั้นใหม่ หมุนวงล้อเพื่อปรับระดับเสียงของทุกคลิป กด `STOP/PLAY` เพื่อหยุดทั้งหมด การกด **Pause control** หรือเปลี่ยนโปรไฟล์จะหยุดเสียงด้วย

VB-CABLE เป็น donationware จาก VB-Audio ผู้ใช้สามารถสนับสนุนผู้พัฒนาหรือซื้อไลเซนส์ได้ตามเงื่อนไขของผู้ผลิต [VB-Audio](https://vb-audio.com/Cable/) · [เงื่อนไขการแจกจ่าย](https://vb-audio.com/Services/licensing.htm)

## แพ็กไฟล์สำหรับ GitHub Releases

รัน `pwsh -File scripts/package-windows.ps1` ด้วย Rust สำหรับ Windows x64 MSVC สคริปต์สร้าง ZIP และ SHA-256 ใน `target/dist` ภายในมีแอป CLI คู่มือ ข้อความลิขสิทธิ์ และโปรไฟล์ตัวอย่าง ผู้ใช้ Soundboard ดาวน์โหลดและติดตั้ง VB-CABLE แยกจากผู้ผลิต

## สร้างและตรวจอุปกรณ์

เปิด PowerShell ในโฟลเดอร์โปรเจกต์แล้วรันคำสั่งต่อไปนี้

```powershell
cargo build --release --locked
.\target\release\speed-editor-bridge.exe list
.\target\release\speed-editor-bridge.exe monitor
```

โหมด `monitor` แสดงปุ่มที่กดหรือปล่อยและค่าดิบจากวงล้อ กด Ctrl+C เพื่อปิดก่อนเปิดโหมดควบคุมแอป

## ใช้กับ FilmCraft

เริ่ม FilmCraft จาก PowerShell เดียวกับ bridge เพื่อให้ทั้งสองโปรแกรมรับ token เดียวกัน เปลี่ยนพาธหากติดตั้ง FilmCraft ไว้ที่อื่น

```powershell
$tokenBytes = [byte[]]::new(32)
$random = [Security.Cryptography.RandomNumberGenerator]::Create()
try {
    $random.GetBytes($tokenBytes)
} finally {
    $random.Dispose()
}
$env:FILMCRAFT_CONTROL_TOKEN = ([BitConverter]::ToString($tokenBytes) -replace '-', '').ToLowerInvariant()

Start-Process -FilePath 'C:\Program Files\FilmCraft\filmcraft.exe' -ArgumentList '--control', '9876'
.\target\release\speed-editor-bridge.exe filmcraft --verbose
```

รอให้โปรเจกต์เปิดใน FilmCraft ก่อนใช้ปุ่มหรือวงล้อ เพิ่ม `'--demo'` ใน `-ArgumentList` เพื่อทดลองกับโปรเจกต์เดโม ถ้าต้องเปลี่ยนพอร์ต ให้ใช้ค่าเดียวกันกับ `--control` ของ FilmCraft และ `--port` ของ bridge

| อุปกรณ์ | การทำงานใน FilmCraft |
| --- | --- |
| วงล้อ | เลื่อน playhead เป็นจำนวนเฟรม |
| `STOP_PLAY` | เล่นหรือหยุด |
| `IN` / `OUT` | ตั้งจุด In / Out บน Program Monitor |
| `SPLIT` | Add Edit ที่ playhead ตามแทร็กที่ถูกเลือกเป็นเป้าหมาย |

ใช้ `--counts-per-frame 6000` เพื่อให้วงล้อไวขึ้น หรือใช้ค่าที่มากกว่า 12000 เพื่อให้ช้าลง ใช้ `--invert-jog` เพื่อกลับทิศทาง

## ใช้คีย์ลัดกับโปรแกรม Windows

คัดลอก [โปรไฟล์ตัวอย่าง](profiles/filmcraft-shortcuts.json) แล้วแก้ `executable` ให้ตรงกับชื่อไฟล์โปรแกรม เช่น `editor.exe` ตั้งชื่อปุ่มตามที่แสดงในโหมด `monitor` แล้วระบุคีย์ เช่น `Space`, `F6`, `Left` หรือ `Ctrl+Shift+K` สามารถละ `jog` ได้หากต้องการใช้เฉพาะปุ่ม

```powershell
.\target\release\speed-editor-bridge.exe shortcuts .\profiles\filmcraft-shortcuts.json --verbose
```

bridge ส่งคีย์เฉพาะเมื่อหน้าต่างของไฟล์โปรแกรมที่ระบุอยู่หน้าสุด ตรวจคีย์ลัดจริงของโปรแกรมให้ตรงกับโปรไฟล์ก่อนใช้

## การเชื่อมต่อ

รุ่นนี้เน้น USB และโหมดวงล้อแบบ relative เมื่อสายหลุด โปรแกรมจะค้นหาอุปกรณ์อีกครั้ง และจะต่ออายุ handshake ตามเวลาที่อุปกรณ์แจ้ง หาก FilmCraft ขาดการเชื่อมต่อ bridge จะต่อใหม่เมื่อมีอินพุตถัดไป คำสั่งที่ส่งไปแล้วและไม่ได้รับคำตอบจะไม่ถูกส่งซ้ำ

ส่วนอ่าน HID และส่วน FilmCraft แยกจากการส่งคีย์ลัดบน Windows การยืนยันการใช้งานรุ่นนี้ทำบน Windows x64

- [FilmCraft 0.20.1 Control Protocol](https://github.com/storytold/filmcraft/blob/v0.20.1/docs/control-protocol.md)
- [LightCraft workflow และคีย์ลัด](https://craft.wiki/apps/lightcraft/workflows/)
- [PhotoCraft 0.23.1 คีย์ลัดตั้งต้น](https://github.com/storytold/photocraft/blob/v0.23.1/crates/engine/src/shell_commands.rs)
- อัลกอริทึม handshake ดัดแปลงจาก [bmd.py ของ Sylvain Munaut](https://github.com/smunaut/blackmagic-misc/blob/master/bmd.py) ภายใต้ [Apache-2.0](LICENSE-APACHE-2.0)
