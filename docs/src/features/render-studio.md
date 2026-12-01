# Render Studio

A Render Studio is a tab that makes a picture of a Part Studio or an Assembly: the model lit by
an environment, with its parts' colours and materials, saved as a PNG image.

- **+ › Create Render Studio** in the tab bar makes one, for the tab you were in.
- The panel on the left sets the model, the environment, the camera and the output.
- The view shows a preview, which starts again whenever a setting or the model changes.
- **Render…** makes the image at its full size and saves it.

Every change in the panel is an undo step.

## The panel

The panel on the left holds the Render Studio's settings, in five groups.

- **Model**: the Part Studio or Assembly to render.
- **Environment**: the light around the model, the background and the ground shadow.
- **Camera**: where the model is seen from.
- **Output**: the image's size, quality, exposure and seed.
- **Materials**: how each part will look.

**Model.** A new Render Studio renders the tab that was open when it was made, or the document's
first Part Studio or Assembly. For a Part Studio with configurations, its list and checkbox
inputs are shown below the model: the render shows the configuration chosen here, and the Part
Studio keeps showing its own.

**Environment.** **Environment** is the lighting: **Studio**, **Soft light**, **Outdoor** or
**Sunset**. **Rotation** turns its lights about the vertical in steps of 45°. **Background** is
what is behind the model: **Environment** (the environment's own backdrop), **White**, or
**Transparent**, which leaves the PNG see-through there. **Ground shadow** adds the model's shadow
on the ground under it; nothing else of the ground is drawn.

**Camera.** **View** is **Current view** (see
[below](#use-the-models-current-view-as-the-camera)) or a named view: **Isometric**,
**Trimetric**, **Front**, **Back**, **Left**, **Right**, **Top** or **Bottom**. Uncheck
**Perspective** for an orthographic image. The camera always frames the whole model.

**Output.** **Size** is the image's size in pixels, from 1280 × 720 to 3840 × 2160, or 1080 ×
1080 for a square. **Quality** is how many samples each pixel takes, from **Draft (16 samples)**
to **Best (1024 samples)**: more samples take longer and leave less noise. **Exposure** makes the
image darker or brighter, from −1 EV to +1 EV. **Seed** is the number the render's randomness
starts from: type another and press <kbd>Enter</kbd> for a different pattern of noise, or keep
it to get the same image again. **Denoise** smooths away the noise that is left.

**Materials.** The list shows each part of the model with its colour and the finish the render
gives it. The colour is the part's appearance. A part whose material is a metal (an aluminium,
steel, iron, brass, bronze, copper or titanium) is rendered as metal, and takes the metal's own
colour if it has no appearance. Other parts are rendered as non-metals (the list calls them
dielectric), glossier for some plastics. Hidden parts are left out. To change a part's look, go
to its Part Studio, right-click the part and choose **Assign material…** or **Edit appearance…**.

The preview takes 16 samples at the size of the view, whatever **Quality** says, and the caption
under it says how far it is.

## Show or hide the feature list

The first button of the toolbar hides the panel on the left of the view, or shows it again. In a
Render Studio that panel holds the settings described above instead of a feature list.

- Click it to hide the panel and give the picture the whole width.
- Click it again to bring the panel back.
- Its arrow points up while the panel is shown and down while it is hidden.

## Render

Render makes the image at its full size and quality, and saves it as a PNG file. The button is in
the toolbar and at the foot of the panel.

- **File name**: the file's name, at first the model's; an existing file is kept, and the new
  one gets a number.
- **Size** and **Quality**: the image's size in pixels and how many samples it takes.
- **Folder**: where the file goes, at first your Downloads folder; **Browse…** chooses another.
- **Render** starts: the view shows the image as it forms and the panel how far it is, with
  **Cancel** to stop.

When the render is done, a notice says where the file is, and the view keeps showing the result
until a setting or the model changes. The **Size** chosen in the dialog becomes the Render
Studio's; the **Quality** chosen there is for this render only.

The image is the same for the same seed, so a render can be repeated exactly.

## Use the model's current view as the camera

This button points the camera the way the model's own tab is looking at it, which is the same as
choosing **Current view** for the camera's **View**.

- Turn the model in its Part Studio or Assembly until it looks right.
- Come back to the Render Studio and click the button.
- Click it again after turning the model some more: the camera doesn't follow by itself.

Only the direction of the view is taken. The camera still frames the whole model, whatever the
zoom of the model's tab, and **Perspective** stays as it is set in the panel.
