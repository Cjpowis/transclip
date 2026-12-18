# Test fixtures

`four-score.opus`: 5.8 seconds of speech for the real-model test
(`transcribe::tests::the_real_model_hears_speech`): "Fourscore and seven years
ago our fathers brought forth on this continent a new".

It's the 23.5 to 29.3 second stretch of LibriVox's reading of the Gettysburg
Address, <https://archive.org/details/gettysburg_johng_librivox>, file
`gettysburg_address.mp3` (licence there:
<http://creativecommons.org/licenses/publicdomain/>; LibriVox recordings are
in the public domain). Made with ffmpeg 8 on 18 December 2026:

    ffmpeg -i gettysburg_address.mp3 -ac 1 -ar 16000 -c:a pcm_s16le full.wav
    ffmpeg -ss 23.5 -to 29.3 -i full.wav -c:a pcm_s16le cut.wav
    ffmpeg -i cut.wav -c:a libopus -b:a 24k -ac 1 four-score.opus

Encoding again won't give the same bytes (the encoder's version is written
in the file), so its SHA-256 identifies only this file:
`8527557c247a9cfdfc69cfcd22bb1fad4047998e3277222e5966b0383514b8cf`.
