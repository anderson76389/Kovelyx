# Measured reference geometry and RGB

Actual released-component traces, dark English, scale and density 1, frames 79.
Bounds below are inclusive integer pixels for the **solid RGB (245,245,245)**
primary button fill, not its anti-aliased outer border. Background RGB is sampled
at exact image pixel (0,0), (W/2,0), (0,H-1), (W-1,H-1), in that order.
For profile circles and Manage pill, centers/bounds are approximate visual
outer geometry (pixel edge vs logical-coordinate distinction).

| Viewport | Sign In fill bounds x0,y0–x1,y1 | Auth RGB background samples |
|---|---|---|
| 1280×720 | 856,322–1210,381 | 33/17/59; 18/10/33; 26/14/47; 6/6/6 |
| 1280×800 | 856,362–1210,421 | 33/17/59; 19/10/35; 25/13/44; 6/6/6 |
| 1024×768 | 628,350–959,405 | 33/17/59; 20/11/37; 22/12/40; 6/6/6 |
| 1680×720 | 1158,325–1594,398 | 33/17/59; 16/9/29; 29/15/52; 6/6/6 |
| 2560×720 | 1888,325–2463,398 | 33/17/59; 14/8/24; 32/17/58; 6/6/6 |
| 700×576 | 179,420–520,473 | 33/17/59; 27/15/49; 5/4/9; 0/0/0 |
| 1024×576 | 628,254–959,309 | 33/17/59; 18/10/33; 26/14/47; 6/6/6 |
| 360×640 | 30,443–329,496 | 33/17/59; 32/17/58; 0/0/0; 0/0/0 |

| Viewport | circle 1 and 2 centers (100px diameter) | Manage pill approximate bounds | F initial solid #A459D1 bounds | S initial solid #41C79F bounds |
|---|---|---|---|---|
| 1280×720 | (555,376),(725,376) | 554,499–726,538 | 547,361–564,389 | 715,361–735,389 |
| 1280×800 | (555,416),(725,416) | 554,539–726,578 | 547,401–564,429 | 715,401–735,429 |
| 1024×768 | (427,400),(597,400) | 426,523–598,562 | 419,385–436,413 | 587,385–607,413 |
| 1680×720 | (755,376),(925,376) | 754,499–926,538 | 747,361–764,389 | 915,361–935,389 |
| 2560×720 | (1195,376),(1365,376) | 1194,499–1366,538 | 1187,361–1204,389 | 1355,361–1375,389 |
| 700×576 | (265,261),(435,261) | 264,404–436,443 | 257,246–274,274 | 425,246–445,274 |
| 1024×576 | (427,304),(597,304) | 426,427–598,466 | 419,289–436,317 | 587,289–607,317 |

The 700×576 five-profile picker initially has two columns: first two circle
centers (265,261),(435,261); second row y439; fifth left, partly clipped
below the viewport. After wheel the fifth center is (265,362), Manage pill
approximate (264,505)–(436,544). Actual click opens edit state; after its
animation the Add Profile circle occupies (435,362), Done pill approximate
(306,505)–(394,544).

At 360×640 the auth form's left and right logical edges are x30 and x330.
The email field y295–351, password y365–421. Sign In Link starts around y601;
scrolling is required to reach guest action. Subtitle wraps onto two lines.

## Source layout rules (tagged public sources)

`AuthScreen.kt`: split layout at 900dp, compact split at widths <1100dp.
For split layouts scale = clamp(width/1194,1,1.32); form pane width =
clamp(0.30×width,460×scale,720×scale), except compact split uses 460dp.
Brand horizontal pad = clamp(0.055×width,56×scale,128×scale); form pad =
clamp(0.14×calculated formPaneWidth,48,96). Form centered vertically on split;
narrow form max342dp, 30dp side padding, 48dp top, 40dp bottom, vertical scroll.
Colors: primary text #F5F7F8, secondary #969CA3, muted #6E7178; button #F5F5F5;
field white alpha .04 (mobile .035), border white .08, split pane white .022.

Gradient is projected along angle 122° on large screens, with stops
0,.14=#21113B; .26=#1A0E2F; .36=#130A23; .48=#0A060F; .60=#050408;
.70–1=black. Compact angle 148°, stops 0,.12=#21113B; .24=#1A0E2F;
.34=#130A23; .44=#0A060F; .58=#050408; .64–1=black.

`ProfileSelectionScreen.kt`: at >=768dp, centered vertically with horizontally
scrollable row; <768dp, vertically scrollable two-column grid with empty
150dp spacer for odd final card. 150dp card, 20dp gaps, 110dp avatar slot,
100dp avatar, label 16sp with 12dp gap. Manage pill 24dp radius, 24dp
horizontal / 10dp vertical padding. Add Profile only in edit mode, maximum
six profiles. Real release profiles background is from `LaunchScreen`.
