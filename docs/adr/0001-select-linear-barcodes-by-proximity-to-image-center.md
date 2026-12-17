# Select the aimed-at symbol by proximity to the image center

A shipping label can carry several symbols, and the person holding the camera
can aim at the one they want. The linear-only and automatic readers return the
successfully decoded symbol closest to the center of the supplied image, even
when the candidates have different formats. A work limit that leaves a closer
candidate unresolved produces an incomplete-search result so that applications
can retry without accepting an unintended symbol.
