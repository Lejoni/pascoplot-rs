# TODO

- [x] Find a good solution for user adjustable fontsizes.
- [x] Rework Sensors sidebar, to be hideable and maybe resizeable.
- [ ] Implement PASCO native periodic push streaming (>20 Hz across all channels simultaneously).

---

## Guide: Capturing PASCO Periodic Streaming Commands via SPARKvue 4 (Samsung Galaxy S24 Ultra)

To unlock true 20–100+ Hz streaming on all channels at once, we only need to see the exact **Start Periodic** and **Stop Periodic** command bytes that SPARKvue 4 writes to the sensor. One ~30-second capture from your S24 Ultra gives us everything.

### 1. Enable Bluetooth HCI Snoop Logging (Order Matters!)

1. Turn **Bluetooth OFF** in Quick Settings *(Android only attaches the snoop logger when Bluetooth starts fresh)*.
2. Open **Settings → Developer options**.
3. Find **Enable Bluetooth HCI snoop log** and set it to **Enabled** *(if One UI offers a dropdown, pick **Enabled** rather than a filtered option)*.
4. Turn **Bluetooth ON** again.

### 2. Record a Short 3-Run Sequence in SPARKvue 4

A **Smart Cart** is ideal (it has 4 channels), though a Force Accel or Motion sensor works great too. Keep other Bluetooth devices (watch/earbuds) quiet or disconnected if convenient, though not strictly required.

1. Open **SPARKvue 4** → **Sensor Data**.
2. Connect to **one** PASCO sensor and wait **~5 seconds** after it connects.
3. **Run 1 (20 Hz, 1 channel)**: Enable only one measurement (e.g. **Position** or **Force**), set the sample rate to **20 Hz**, press **Start**, record **~3 seconds**, press **Stop**.
4. **Run 2 (50 Hz, same channel)**: Change the sample rate to **50 Hz**, press **Start**, record **~3 seconds**, press **Stop**. *(Comparing 20 Hz vs 50 Hz makes the sample-period bytes jump right out!)*
5. **Run 3 (100 Hz, 2 channels)**: Enable a second channel (e.g. **Position + Force**), set the sample rate to **100 Hz**, press **Start**, record **~2 seconds**, press **Stop**.
6. Disconnect the sensor in SPARKvue.

> Note down the sensor model and the exact rates you used (e.g. `Smart Cart, 20 / 50 / 100 Hz`).

### 3. Extract the Log from the S24 Ultra

#### Option A: Directly on the phone (no PC needed at school)
1. Open **Settings → Developer options → Bug report**.
2. Select **Full report** → tap **Report**.
3. Wait 1–3 minutes until the **"Bug report captured"** notification appears.
4. Transfer the `.zip` file to your laptop (USB, Quick Share, email/cloud, etc.) — e.g. save it under `~/Documents/`.

#### Option B: Via USB cable on your laptop (`adb`)
With **USB debugging** enabled on the phone:
```bash
adb bugreport ~/Documents/sparkvue_capture.zip
```

Inside the `.zip`, the Bluetooth capture lives at:
```text
FS/data/misc/bluetooth/logs/btsnoop_hci.log   (or *.cfa / btsnoop_hci.log.last)
```

Just place the `.zip` or extracted `btsnoop_hci.log` in `~/Documents/` and tell Antigravity where it is—we can parse all the BLE writes (`4a5c000x-0002`) and notifications (`4a5c000x-0003` / `0004`) directly.

### 4. Turn Logging Back Off Afterward

1. **Settings → Developer options → Enable Bluetooth HCI snoop log** → **Disabled**.
2. Toggle **Bluetooth OFF → ON** so the phone stops saving Bluetooth traffic in the background.
