"use strict";
(() => {
  const form = $("speech-config"), fields = form.elements;
  const start = $("live-start"), stop = $("live-stop"), interrupt = $("live-interrupt");
  let call = null;
  function configure(value) {
    fields.enabled.checked = Boolean(value);
    for (const key of ["base_url","stt_model","tts_model","voice","api_key_env"]) {
      fields[key].value = value?.[key] || "";
    }
    $("speech-fields").hidden = !value;
    $("live-mode").hidden = !value;
    $("live-unlock").hidden = !activeVault;
  }
  function notice(text) { $("live-status").textContent = text; }
  function playbackEnd(state) {
    const playing = state.playing;
    state.playing = null;
    if (playing) { playing.onended = null; try { playing.stop(); } catch {} }
  }
  function stopCall() {
    $("live-pass").value="";
    const state=call;
    if (!state) return;
    call=null;
    state.passphrase="";
    state.abort.abort();
    playbackEnd(state);
    if (state.tap) { state.tap.port.onmessage=null; state.tap.disconnect(); state.tap.port.close(); }
    state.media?.getTracks().forEach(track=>track.stop());
    if (state.ctx && state.ctx.state !== "closed") state.ctx.close().catch(()=>{});
    start.hidden=false;
    stop.hidden=true;
    interrupt.hidden=true;
    notice("Live Mode stopped.");
  }
  fields.enabled.onchange=()=>{$("speech-fields").hidden=!fields.enabled.checked;};
  action(form,async ()=>{
    if (dirty || fallbackDirty) throw Error("Save other profile changes before editing voice settings.");
    const n=selected;
    const speech=!fields.enabled.checked?null:{
      base_url:fields.base_url.value.trim(),stt_model:fields.stt_model.value.trim(),
      tts_model:fields.tts_model.value.trim(),voice:fields.voice.value.trim(),
      api_key_env:fields.api_key_env.value.trim()||null
    };
    const result=await api("voice/config",{name:n,revision,speech});
    if (n===selected) { stopCall(); await openProfile(n); status(result.message); }
  });
  function wavBase64(chunks, rate) {
    const bytes=new Uint8Array(44+2*chunks.reduce((sum,chunk)=>sum+chunk.length,0));
    const view=new DataView(bytes.buffer);
    const marker=(offset,value)=>{for(let i=0;i<value.length;i++) bytes[offset+i]=value.charCodeAt(i);};
    marker(0,"RIFF"); view.setUint32(4,bytes.length-8,true); marker(8,"WAVEfmt ");
    view.setUint32(16,16,true); view.setUint16(20,1,true); view.setUint16(22,1,true);
    view.setUint32(24,rate,true); view.setUint32(28,rate*2,true);
    view.setUint16(32,2,true); view.setUint16(34,16,true); marker(36,"data");
    view.setUint32(40,bytes.length-44,true);
    let offset=44;
    for(const chunk of chunks) for(const sample of chunk) {
      view.setInt16(offset,Math.max(-1,Math.min(1,sample))*32767,true); offset+=2;
    }
    const parts=[];
    for(let i=0;i<bytes.length;i+=8192) parts.push(String.fromCharCode(...bytes.subarray(i,i+8192)));
    return btoa(parts.join(""));
  }
  function receive(state,chunk) {
    if (call!==state || !["listening","speaking"].includes(state.phase)) return;
    const rms=Math.sqrt(chunk.reduce((sum,value)=>sum+value*value,0)/chunk.length);
    const loud=rms>(state.phase==="speaking"?0.075:0.023);
    if (!state.recording) {
      state.lead=[...state.lead,chunk].slice(-6);
      state.onset=loud?state.onset+1:0;
      if (state.onset < (state.phase==="speaking"?5:3)) return;
      if (state.phase==="speaking") {
        playbackEnd(state);
        state.phase="listening";
        interrupt.hidden=true;
      }
      state.recording=state.lead;
      state.lead=[]; state.silence=0; state.onset=0;
      notice("Listening…");
      return;
    }
    state.recording.push(chunk);
    state.silence=loud?0:state.silence+1;
    if (state.silence>=13 || state.recording.length>=200) {
      const recording=state.recording;
      state.recording=null; state.lead=[];
      voiceTurn(state,recording);
    }
  }
  async function voiceTurn(state,recording) {
    state.phase="working";
    const thread=state.thread, name=state.name;
    const auth={name,revision:state.revision,passphrase:state.passphrase};
    const signal=state.abort.signal;
    const stillHere=()=>call===state && currentThread(name)===thread && name===selected;
    let turnOwned=false;
    try {
      if (thread.pending) throw Error("A reply is already running.");
      notice("Transcribing…");
      const {text}=await api("voice/transcribe",{...auth,wav:wavBase64(recording,state.ctx.sampleRate)},signal);
      if (!stillHere()) return;
      const prompt=Array.from(text).slice(0,2000).join("");
      thread.pending=true; turnOwned=true; thread.error=""; thread.pendingPrompt=prompt;
      if (!thread.turns.length) thread.title=Array.from(prompt).slice(0,48).join("");
      renderChat(); notice("Waiting for a reply…");
      const answer=await streamChat({...auth,prompt,use_context:false,
        history:thread.turns.slice(-6).map(turn=>turn.map(boundedText))},partial=>{
        thread.partial=partial;
        if (!stillHere()) return;
        const line=$("chat-lines").querySelector("[data-partial] p");
        if (line) line.textContent=partial;
        else renderChat();
      },signal);
      if (!stillHere()) return;
      thread.turns=[...thread.turns,[prompt,answer]].slice(-40);thread.count++;saveHistory(name);
      thread.pending=false; turnOwned=false; delete thread.pendingPrompt; delete thread.partial; renderChat();
      notice("Preparing audio…");
      const reply=await fetch("/api/voice/speak",{
        method:"POST",cache:"no-store",signal,
        headers:{"Authorization":"Bearer "+token,"Content-Type":"application/json"},
        body:JSON.stringify({...auth,text:Array.from(answer).slice(0,4096).join("")})
      });
      if(!reply.ok) throw Error((await reply.json()).error || "Could not speak the reply.");
      const buffer=await state.ctx.decodeAudioData(await reply.arrayBuffer());
      if(!stillHere()) return;
      const source=state.ctx.createBufferSource();
      source.buffer=buffer;source.connect(state.ctx.destination);
      source.onended=()=>{
        if(call!==state) return;
        state.playing=null; state.onset=0; state.lead=[]; state.phase="listening";
        interrupt.hidden=true;notice("Listening for you…");
      };
      state.phase="speaking";state.playing=source;interrupt.hidden=false;
      notice("Speaking. Talk to interrupt, or press Interrupt.");
      source.start();
    } catch(error) {
      if (stillHere()) {
        state.phase="listening"; notice(error.message+" You can try again or stop Live Mode.");
      }
    } finally {
      if (turnOwned) {
        thread.pending=false; delete thread.pendingPrompt; delete thread.partial;
        if (selected===name && currentThread(name)===thread) renderChat();
      }
    }
  }
  start.onclick=async ()=>{
    if(call || dirty || fallbackDirty || currentThread(selected).pending) return;
    if(!navigator.mediaDevices?.getUserMedia || !window.AudioWorkletNode) {
      notice("Use a browser with microphone and AudioWorklet support on trusted HTTPS.");return;
    }
    const state={name:selected,revision,thread:currentThread(selected),passphrase:$("live-pass").value,
      phase:"starting",lead:[],onset:0,abort:new AbortController()};
    $("live-pass").value="";
    call=state; start.hidden=true; stop.hidden=false; notice("Waiting for microphone permission…");
    try {
      state.ctx=new AudioContext({sampleRate:16000});
      await state.ctx.resume();
      const media=await navigator.mediaDevices.getUserMedia({audio:{echoCancellation:true,noiseSuppression:true,autoGainControl:true}});
      if(call!==state){media.getTracks().forEach(track=>track.stop());return;}
      state.media=media;
      await state.ctx.audioWorklet.addModule("/voice-worklet.js");
      if(call!==state) return;
      const mic=state.ctx.createMediaStreamSource(media);
      const tap=new AudioWorkletNode(state.ctx,"lauren-mic");
      state.tap=tap; state.mic=mic;
      tap.port.onmessage=({data})=>receive(state,data);
      mic.connect(tap);tap.connect(state.ctx.destination);
      state.phase="listening";notice("Listening for you…");
    } catch(error) {
      if(call===state){stopCall();notice("Microphone unavailable: "+error.message);}
    }
  };
  interrupt.onclick=()=>{
    if(!call) return;
    playbackEnd(call); call.phase="listening"; call.lead=[];call.onset=0;
    interrupt.hidden=true; notice("Listening for you…");
  };
  stop.onclick=stopCall;
  window.addEventListener("pagehide",stopCall);
  window.laurenVoice={configure,stop:stopCall};
})();
