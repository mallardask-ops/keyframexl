#!/usr/bin/env python3
"""Create original, redistributable sampler controls and a DirectWave fixture."""
import argparse, math, pathlib, struct, subprocess, wave
p=argparse.ArgumentParser();p.add_argument('--converter', required=False, default=None);p.add_argument('--stretch-out', required=False, default=None, help='also write a synthetic DWP with Time Stretch / Ticks / SY / SL fields to this path');args=p.parse_args()

def chunk(tag,payload):
 return struct.pack('<III',tag,len(payload),0)+payload

def stretch_fixture():
 # One mono zone exercising every field the importer reads for E3/#30:
 # Ticks=16 in the format block, Time Stretch on at 150% (grain knob .5,
 # smooth .25), SY off, SL on. Layout mirrors src/dwp.rs tests; the 505
 # block layout and mapping flag byte are heuristic (see docs/dwp-validation.md).
 frames=400
 mapping=bytes([60,48,72,1,127,0,0,0,0])+struct.pack('<ff',1.0,.5)+bytes([2,0,0,0,0,2,0,0])
 fmt=struct.pack('<IIII',frames,0,1,16)+struct.pack('<f',48000.0)+struct.pack('<IIIII',0,0,0,0,16)
 stretch=struct.pack('<H',1)+struct.pack('<fff',1.5,.5,.25)
 pcm=b''.join(struct.pack('<h',0 if i<256 or i>=256+frames else round(.25*32767)) for i in range(frames+512))
 zone=b''.join([chunk(500,mapping),chunk(501,b'stretch'),chunk(503,fmt),chunk(505,stretch),chunk(517,pcm),chunk(4,b'')])
 master=bytearray(30);master[6:10]=struct.pack('<f',1.0)
 body=b''.join([chunk(100,bytes(master)),chunk(102,b'Stretch'),chunk(3,zone),chunk(2,b'')])
 return b'DwPr'+struct.pack('<I',0x26)+bytes(28)+chunk(1,body)

if args.stretch_out:
 pathlib.Path(args.stretch_out).write_bytes(stretch_fixture())
 print('wrote',args.stretch_out)
if not args.converter:
 raise SystemExit(0 if args.stretch_out else 'nothing to do: pass --converter and/or --stretch-out')
root=pathlib.Path(__file__).resolve().parents[1]/'tests/fixtures/multizone'
source=root/'source';source.mkdir(parents=True,exist_ok=True)
regions=[]
for name,key,low,high,lo_vel,hi_vel,freq,bright,attack,decay,sustain,release in [
 ('Low soft',48,48,59,1,63,125,False,.08,.12,60,.22),
 ('Low bright',48,48,59,64,127,125,True,.005,.07,80,.40),
 ('High soft',60,60,72,1,63,250,False,.20,.15,40,.25),
 ('High bright',60,60,72,64,127,250,True,.002,.15,70,.60),
]:
 path=source/(name+'.wav')
 # Exact periodic waveform makes the loop endpoints measurable in frames.
 with wave.open(str(path),'wb') as w:
  w.setnchannels(2);w.setsampwidth(2);w.setframerate(48000)
  data=[]
  for i in range(4800):
   phase=2*math.pi*freq*i/48000
   value=(math.sin(phase)+(.3*math.sin(3*phase) if bright else 0))*.35
   data.append(struct.pack('<hh',round(value*32767),round(value*.65*32767)))
  w.writeframes(b''.join(data))
 regions.append(f'<region>\nsample={path.name}\nlokey={low} hikey={high} pitch_keycenter={key} lovel={lo_vel} hivel={hi_vel}\nloop_mode=loop_continuous loop_start=384 loop_end=4223\nampeg_attack={attack} ampeg_decay={decay} ampeg_sustain={sustain} ampeg_release={release}\namp_veltrack=100\n')
(source/'Zones.sfz').write_text('\n'.join(regions))
out=root/'converted';out.mkdir(exist_ok=True)
result=subprocess.run([args.converter,'-s','sfz','-d','directwave',str(source/'Zones.sfz'),str(out)],capture_output=True,text=True,check=True)
(root/'creation.log').write_text(result.stdout+result.stderr)
print(result.stdout)
