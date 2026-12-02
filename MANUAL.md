# PascoPlot User Manual

Welcome to **PascoPlot** — a fast, cross-platform graphing and data-logging app for **PASCO Scientific** wireless Bluetooth sensors.

## Getting Started

This short guide covers the 4 steps you will use in almost every lab or classroom demonstration.

### 1. Connect a Sensor (or Try Simulation Mode)

1. Turn on your PASCO wireless sensor — its Bluetooth LED should blink red.
2. In the left **Sensors** panel, click **Scan (S)** to search for nearby sensors, or click **By ID (I)** and type the 6-digit number printed on the sensor (for example `237-867`).
3. Click **Connect** on the sensor card once it appears.

> **Tip:** Don't have a physical sensor handy? Click **+ Simulate / Function (M)** to attach a virtual Motion, Force, Temperature, Pressure, or Custom Function sensor and practice every feature immediately.

### 2. Choose a Sample Rate and Record

1. Near the bottom of the **Sensors** panel, choose a **Sample rate** (`20Hz` or `50Hz` is great for most classroom labs; use `100Hz`–`500Hz` for fast impacts or oscillations).
2. Press **Record (Space)** to start collecting live data.
3. Press **Stop Recording (Space)** when finished. Pressing **Record** again automatically creates a new **Run** without erasing your earlier measurements.

### 3. Explore Your Graph

- **Move around:** Drag inside the graph while **Pan (P)** is active.
- **Zoom:** Scroll the mouse wheel over the graph to zoom both axes, or drag directly along the **X-axis** or **Y-axis** numbers to stretch or compress just that axis.
- **Reset view:** Double-click the graph or press **Fit (0)** to fit all data cleanly back into view.
- **Inspect values:** Hover over any curve to read exact coordinates. Turn on **Slope** in the graph header to see the instantaneous rate of change at your cursor.
- **Flip sign or follow live data:** Click **± Flip** in a graph's header to invert just that graph's Y-axis, or keep **Follow** enabled to watch a zoomed-in time window scroll along during live recording.

### 4. Analyze, Save, or Export

- **Curve fits & stats:** Switch to **Range (R)** and drag across the interesting portion of a graph, then choose **Stats**, **LinReg**, **QuadReg**, **SineReg**, or **Integral** from the graph's analysis dropdown.
- **Save your session:** Click **Save** in the left panel to save a `.pascoplot` file containing all runs, graphs, layouts, and calculations.
- **Export for lab reports:** Click **CSV (E)** to export spreadsheet data for Excel/LibreOffice/Google Sheets, or click **PNG** / **SVG** in any graph header to save a high-resolution image.

> **Note:** You can keep this manual open on a second monitor or workspace while working in PascoPlot. Press `F1` at any time to toggle it.

---

## Connecting Sensors

### Scanning vs. Connecting by 6-Digit ID

- **Scan (S):** Searches for all powered-on PASCO wireless sensors nearby and adds discovered sensors to the **Sensors** list. Click **Connect** on any sensor you want to use.
- **By ID (I):** Connects directly to a specific sensor using the 6-digit code printed on its label (such as `055-808`). This is especially handy in a busy classroom when many students have sensors turned on at the same time.

### Multi-Sensor Experiments

You can connect **multiple PASCO sensors at once** (for example, two Force sensors for Newton's Third Law, or a Motion sensor plus a Force sensor). Each sensor gets its own distinct color dot on its card and on the graphs.

When multiple sensors measure the same quantity (such as **Force**), a row of colored sensor chips appears under the graph header so you can toggle individual sensors on or off per graph.

### Sensor Card Controls

Each connected sensor card shows:

- **Battery badge** (green, or red at 20% and below) when reported by the sensor.
- **Measurements** available on that sensor (including automatic derived kinematics such as Velocity and Acceleration for Motion / Smart Cart sensors).
- **Zero:** Sets the sensor's current reading as `0.0` (useful before measuring force, weight, or displacement). Click **Zero** again to clear the zero offset. If you click **Zero** before recording starts, it shows `Zero*` and automatically zeroes on the first incoming sample.
- **Options:** Rename the sensor (for example, `"Cart A"` or `"Left Force"`) or assign a custom curve color.
- **Disconnect / Remove:** Disconnects a live Bluetooth sensor while **keeping any data you already recorded** so your graphs stay intact.

### Simulation Mode & Custom Functions

Click **+ Simulate / Function (M)** to add virtual sensors without hardware:

- **Simulated Physics Sensors:** Motion / Cart, Force, Temperature, Light, Pressure, and more. Use **+5 s (F)** to instantly generate 5 seconds of simulated data.
- **TI-84 Custom Function (Y):** Plot any mathematical function of time `t` (for example `2*sin(3*t)` or `0.5*9.81*t^2`) alongside real sensor data to compare theory with experiment.

### //code.Node & //control.Node Controls

When a PASCO **//code.Node** or **//control.Node** is connected, an interactive control drawer automatically appears above the graphs for controlling LEDs, RGB lights, speakers, servos, stepper motors, and power outputs.

---

## Recording & Sample Rates

### Starting, Stopping, and Multiple Runs

- Press **Record (Space)** (or click **Record**) to start recording, and press `Space` again to stop.
- Every time you start a new recording after collecting data, PascoPlot creates a new **Run** (`Run 1`, `Run 2`, ...) in the **Runs** bar above the graphs.
- **Comparing runs:** Click a run chip to make it active, or right-click (or click the active run chip) to show/hide it on the graphs. Use **+ New Run** to create an empty run manually, or **Delete Active** to remove the selected run.
- **Clear (C):** Clears data in the active run only, leaving other runs untouched.

### Choosing a Sample Rate (5–500 Hz)

Use the **Sample rate** presets (`5Hz`, `10Hz`, `20Hz`, `50Hz`, `100Hz`, `200Hz`, `250Hz`, `500Hz`) at the bottom of the Sensors panel (or the compact Hz dropdown in the top bar when the sidebar is hidden):

| Typical Experiment | Recommended Rate |
| --- | --- |
| Heating, cooling, weather, slow motion | `5Hz` – `20Hz` |
| Cart on a track, pendulum, spring oscillation | `50Hz` – `100Hz` |
| Collisions, impacts, fast vibrations | `200Hz` – `500Hz` |

Next to **Sample rate**, PascoPlot shows the estimated Bluetooth data rate (for example `BLE 1.0 KB/s (1ch)`). Only channels actually displayed on at least one graph are streamed from the sensor.

> **Tip:** PascoPlot shows a two-tier Bluetooth load warning when rates get high: a yellow **Near BLE limit** caution (`2.5–3.5 KB/s`, such as `500Hz` on a 3-axis accelerometer/gyroscope channel) where short bursts work well but long runs may drop packets on some adapters, and a red **High BLE load** warning (`> 3.5 KB/s`, such as `500Hz` across multiple channels) where the sensor's internal buffer may fill. Lower the sample rate or remove unused graphs/channels from that sensor if you hit dropped packets or buffer limits.

### Triggers & Auto-Stop

Click **Trigger** to configure automatic **Start** and **Stop** conditions using time, measurement values, or both:

- **Start Delay (time):** Waits a set number of seconds after pressing **Record** before saving data (handy when you need a moment to step over to a track or release a cart).
- **Start Value Threshold:** Arms recording (**Armed — Stop**) and waits until a chosen measurement crosses a rising (`≥`) or falling (`≤`) threshold before logging starts at `t = 0.0 s`. If combined with a Start Delay, PascoPlot waits for the delay first and then arms the value threshold.
- **Stop After Duration (time):** Automatically stops recording after a set number of seconds of collected data.
- **Stop Value Threshold:** Automatically stops recording when a measurement crosses a rising (`≥`) or falling (`≤`) threshold (for example, stopping once Force drops back below `1.0 N`). If both duration and value stop are enabled, whichever happens first stops the run.

Value triggers automatically match your sensor's **Zero** offset and per-graph **± Flip** sign. When any trigger condition is active, the button displays `Trigger *`.

---

## Graphs & Workspace Layout

### Navigating a Graph

| Action | Gesture / Shortcut |
| --- | --- |
| Pan (scroll around) | Drag inside graph (in **Pan (P)** mode) |
| Select analysis region | Drag inside graph (in **Range (R)** mode) |
| Zoom both axes | Mouse scroll wheel over graph |
| Zoom X-axis only | Drag left/right on the bottom X-axis numbers, or scroll over the X-axis |
| Zoom Y-axis only | Drag up/down on the left Y-axis numbers, or scroll over the Y-axis |
| Auto-fit one graph | Double-click inside the graph |
| Auto-fit all graphs | Click **Fit (0)** or press `0` |

### Graph Header Controls

Every graph pane has its own independent toolbar:

- **Y: / X: selectors:** Pick which measurement to plot on each axis. You can plot against **Time** or create XY scatter/phase plots (such as **Force vs. Position** or **Velocity vs. Position**).
- **Analysis dropdown:** Choose a curve fit, summary statistics, or area under the curve (see **Analysis & Calculations**).
- **Smoothing dropdown:** Apply optional noise smoothing (`Raw`, `Moving Avg 3`, `Moving Avg 5`, `Savitzky-Golay 5`, or `Savitzky-Golay 7`) without altering the saved raw data.
- **± Flip:** Inverts the Y-axis sign (`y` → `-y`) **for that graph only** — useful when a sensor is mounted backwards without flipping other channels.
- **Follow:** Enabled by default on time-based graphs. When you manually zoom the X-axis during or before a live run (for example to a 10-second window), **Follow** smoothly scrolls that window along with the latest incoming data. Dragging horizontally pauses **Follow** so you can inspect earlier data; click **Follow** or press `0` to jump back to live data.
- **FFT:** Switches that graph to a **Frequency Spectrum (FFT)** view with its own independent zoom/pan bounds.
- **Slope:** Shows a live tangent line and numerical slope readout (`dy/dx`) under your mouse cursor.
- **SVG / PNG:** Exports a publication-ready image of that graph.
- **Max / Restore:** Maximizes a single graph to fill the entire workspace. Press `Esc` or click **Restore** to return to the tiled layout.

### Multi-Graph Tiling & Projector Layout

- Click **+ Add Graph (G)** to display up to **4 synchronized graphs** at once.
- Switch instantly between **Stack**, **Columns**, **Grid**, and **Tabs** layout presets in the top toolbar, or drag pane tabs and borders to customize the split layout.
- **Lock X** / **Lock Y:** Keep X or Y zoom/pan synchronized across all graphs when comparing aligned time series (such as Position, Velocity, and Acceleration).
- **Hide Sensors Sidebar (`B` or `«`):** Collapses the left panel so your graphs get 100% of the window width — ideal for classroom projectors. Essential controls (**» Sensors**, **Record**, sample rate, **Clear**, **Trigger**) automatically appear in compact form in the top toolbar.

---

## Analysis & Calculations

### Selecting a Range for Analysis

By default, analysis tools apply to the entire visible curve. To analyze just one part of a run (for example, while a cart is coasting freely):

1. Click **Range (R)** (or press `R`).
2. Drag horizontally across the region of interest on the graph.
3. To clear the selection, click the **Clear range** pill that appears in the graph header (or switch back to **Pan (P)**).

### Statistics, Curve Fits, and Integrals

Open the analysis dropdown in any graph header to choose:

- **Stats:** Displays count, mean, minimum, maximum, and sample standard deviation (`σ`).
- **Linear (`LinReg`):** `y = a*x + b` with slope, intercept, and `R²` goodness-of-fit.
- **Quadratic (`QuadReg`):** `y = a*x^2 + b*x + c` (ideal for constant-acceleration position vs. time).
- **Exponential (`ExpReg`):** `y = a * e^(b*x)` (cooling curves, capacitor discharge, radioactive decay).
- **Power (`PowerReg`):** `y = a * x^b`.
- **Sinusoidal (`SineReg`):** `y = a * sin(b*x + c) + d` (pendulums, springs, harmonic motion).
- **Inverse (`InverseReg`) & Inverse-Square (`InverseSquareReg`):** `y = a/x + b` (Boyle's law) and `y = a/x^2 + b` (light intensity vs. distance).
- **Integral (`∫ y dx`):** Shades and computes the numerical area under the curve (for example, impulse from Force vs. Time, or work from Force vs. Position).

### Frequency Analysis (FFT)

Click **FFT** in any graph header to inspect the dominant oscillation frequencies in Hz. You can pan, zoom, and hover the FFT spectrum just like a normal graph; switching **FFT** off returns immediately to your previous time-domain view.

### Live Calculated Columns (`ƒ(x) Calc`)

Click **ƒ(x) Calc (K)** (or press `K`) to define new live quantities computed from your recorded measurements — for example:

- Kinetic energy: `0.5 * 0.25 * Velocity^2`
- Acceleration from force: `Force / 0.5`
- Mechanical power: `Force * Velocity`

Calculated columns update live during recording and appear in every graph's **Y:** and **X:** selectors, the Data Table, and CSV exports. Standard math functions (`sin`, `cos`, `tan`, `sqrt`, `abs`, `ln`, `log`, `exp`) and constants (`pi`, `e`) are supported.

---

## Data Table, Saving & Exporting

### Data Table

Click **Table (T)** (or press `T`) to open or hide a live spreadsheet view of your active run's samples. Like any graph, the Data Table can be tiled beside your graphs, docked in a tab, or maximized with **Max**.

### Saving & Opening `.pascoplot` Sessions

- **Save:** Saves your entire workspace — all runs, sensor metadata, graph configurations, layouts, and calculated columns — into a single `.pascoplot` file.
- **Open:** Loads a saved `.pascoplot` project or imports an external `.csv` file.
- PascoPlot automatically remembers the **last folder** you saved to or opened from, so you do not have to navigate back to your lab folder each time.

### Exporting CSV & Graph Images

- **CSV (E):** Exports the active run's time, measurements, and calculated columns to a standard `.csv` file ready for Excel, LibreOffice Calc, Google Sheets, or Python.
- **PNG / SVG:** Click **PNG** or **SVG** in any graph's top-right corner to export a clean, publication-ready image (including active curve fits, shaded integrals, and your current projector font scale).

---

## Display, Themes & Shortcuts

### Projector Font Scaling (`Aa`)

Click **Aa** in the top-right toolbar to adjust text sizes for classroom projectors:

- **Data Text Size (Projector):** Scales graph axis labels, legends, cursor readouts, analysis results, Data Table text, and exported PNG/SVG labels from `100%` to `200%` without shrinking your graph area with oversized buttons.
- **Whole-UI Scale (`Ctrl++` / `Ctrl+-` / `Ctrl+0`):** Scales every button, panel, and dialog across the entire application (including this manual window).

### Themes (`Light` / `Dark` / `Auto`)

Choose **Light**, **Dark**, or **Auto** in the top-right toolbar. **Auto** follows your desktop theme automatically (including live Omarchy desktop theme synchronization on Linux).

### Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Space` | Start or stop recording (creates a new run automatically) |
| `S` | Scan for nearby PASCO Bluetooth sensors |
| `I` | Connect to a sensor by its 6-digit ID |
| `M` | Open Simulate / Function dialog |
| `Y` | Add a TI-84 custom function sensor |
| `K` | Open Live Calculated Columns dialog |
| `T` | Toggle the Data Table pane |
| `B` or `Ctrl+B` | Hide or show the Sensors sidebar |
| `G` | Add a synchronized graph (up to 4) |
| `P` / `R` | Switch between **Pan** and **Range Select** tools |
| `0` | Reset all graph zoom/pan views to auto-fit |
| `F` | Generate 5 seconds of simulated data |
| `C` | Clear data in the active run |
| `E` | Export active run to CSV |
| `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Zoom entire UI in, out, or reset to 100% |
| `Esc` | Close open dialog, or restore a maximized pane |
| `F1` | Open or close this User Manual window |
| `?` | Toggle the quick Keyboard Shortcuts popup |
| `Q` | Quit PascoPlot |

---

## Troubleshooting

### My Sensor Doesn't Appear in Scan

1. Make sure the sensor is powered on and its **Bluetooth LED is blinking red** (a solid or green LED usually means it is already connected to another computer, tablet, or phone).
2. Confirm Bluetooth is enabled on your computer.
3. Try **By ID (I)** and type the 6-digit code printed on the sensor label.
4. On Linux, make sure the Bluetooth service (`bluetoothd`) is running.

### Recording Stopped With a Sensor Buffer / Overflow Message

At very high sample rates with multiple active channels (for example, `500Hz` across 3 channels at once), the sensor produces data faster than Bluetooth Low Energy can transfer it, causing the sensor's internal buffer to fill up.

- **All samples collected before the stop are safely kept.**
- To record longer runs, lower the sample rate (for example `200Hz` or `250Hz`) or close graphs for channels you don't need.

### Gravity or Force Reading Looks Slightly Offset at Rest

- **Force sensors** always need a quick **Zero** before measuring because load cells shift slightly with temperature and orientation.
- **Accelerometers** in well-used lab sensors can develop a small static zero-g offset over time (for example reading `9.3 m/s²` right-side-up and `-10.3 m/s²` upside-down, whose half-span is still `9.8 m/s²`). PascoPlot automatically loads each sensor's on-chip factory calibration when connecting; if a particular axis still shows a small offset at rest, you can verify it by flipping the sensor upside-down or using **Zero** for relative acceleration experiments.

### Collecting a BLE Diagnostic Log for Bug Reports

If a specific PASCO sensor behaves unexpectedly:

1. Click **Log** at the top of the **Sensors** sidebar and toggle **Logging: ON**.
2. Connect the sensor and reproduce the issue.
3. Click **Open Folder** or **Copy Path** in the **Log** menu and attach the `.log` file when reporting the issue.
