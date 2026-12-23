# Intel Quick Sync
- **Less work per picture with Intel Quick Sync.** The picture now stays in graphics memory from the capture to the encoder. Before, each one was copied to main memory and back. If a graphics driver refuses that, the stream goes on in the old way, without starting again.
