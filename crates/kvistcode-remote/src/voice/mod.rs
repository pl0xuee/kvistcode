//! Voice, shared by the desktop app and the headless server: the dictation model (download,
//! local transcription with whisper.cpp), the wake phrase's ear, and Talk to Kvistcode (the
//! OpenAI Realtime session, its tools and its cost). Where the audio comes from is up to the
//! host: the desktop app opens this computer's microphone and speakers, the server gets them
//! from the browser (`commands::voice`).

pub mod assistant;
pub mod dictation;
pub mod wake;
