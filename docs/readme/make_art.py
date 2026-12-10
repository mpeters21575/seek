"""Regenerates the README artwork in docs/readme/: the cover and the pull quotes.

Run from the repository root:  python3 docs/readme/make_art.py FONT_DIR

FONT_DIR must hold static TrueType instances of these fonts, named as below:
  Playfair Display (OFL, github.com/google/fonts, ofl/playfairdisplay):
      pf-900.ttf (Black), pfi-400.ttf (Italic), pfi-700.ttf (Bold Italic)
  Inter and JetBrains Mono, from crates/seek-app/ui/fonts, converted with
  fontTools.varLib.instancer: inter-400.ttf, inter-500.ttf, inter-600.ttf

Text in the SVGs is converted to outlines, so they look the same on every machine
and embed no font files. Needs: pip install pillow fonttools uharfbuzz
"""
import sys
from PIL import Image, ImageDraw, ImageFont, ImageFilter
F = sys.argv[1].rstrip('/') + '/'
R = './'
OUT = 'docs/readme'

import uharfbuzz as hb
from fontTools.ttLib import TTFont
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
_c={}
def font(n):
    if n not in _c:
        p=F+n+'.ttf'; blob=hb.Blob.from_file_path(p); face=hb.Face(blob); f=hb.Font(face)
        _c[n]=(f,TTFont(p),face.upem)
    return _c[n]
def width(name,size,text,track=0):
    f,tt,upem=font(name); buf=hb.Buffer(); buf.add_str(text); buf.guess_segment_properties()
    hb.shape(f,buf,{'kern':True,'liga':True})
    return sum(p.x_advance for p in buf.glyph_positions)*size/upem + track*(len(text)-1)
def path(name,size,text,x,y,track=0,anchor='start'):
    f,tt,upem=font(name); gs=tt.getGlyphSet(); order=tt.getGlyphOrder()
    buf=hb.Buffer(); buf.add_str(text); buf.guess_segment_properties()
    hb.shape(f,buf,{'kern':True,'liga':True})
    s=size/upem
    if anchor!='start':
        w=width(name,size,text,track); x-= w if anchor=='end' else w/2
    out=[]; cx=x
    for info,pos in zip(buf.glyph_infos,buf.glyph_positions):
        g=order[info.codepoint]
        pen=SVGPathPen(gs, lambda v: f'{v:.1f}'.rstrip('0').rstrip('.'))
        gs[g].draw(TransformPen(pen,(s,0,0,-s,cx+pos.x_offset*s,y-pos.y_offset*s)))
        d=pen.getCommands()
        if d: out.append(d)
        cx+=pos.x_advance*s+track
    return ''.join(out)

# ---- pull quotes ----
Q=[('quote-bitmask',['One AND instruction rejects any name','that lacks a letter of the query.'],''),
   ('quote-hostile',['A 1 MB PDF that inflates to 200 MB','is a test case, not a crash.'],'04  /  BUILT TO RUN FOR WEEKS'),
   ('quote-local',['No account, no telemetry,','no admin rights. Nothing leaves your PC.'],'07  /  GETTING IT')]
THEMES={'dark':dict(ink='#ece9e2',mute='#a29e94',amber='#f2b35a',rule='#3a3731'),
        'light':dict(ink='#1b1a17',mute='#6b675f',amber='#b8741c',rule='#d6d0c4')}
W=880; size=40; lh=54
for name,lines,credit in Q:
  for th,c in THEMES.items():
    H=36+lh*len(lines)+10
    parts=[f'<svg xmlns="http://www.w3.org/2000/svg" width="{W}" height="{H}" viewBox="0 0 {W} {H}" role="img"><title>{" ".join(lines)}</title>']
    parts.append(f'<rect x="{W/2-40}" y="0" width="80" height="3" fill="{c["amber"]}"/>')
    y=40+lh*0.62
    for i,l in enumerate(lines):
      t=('“' if i==0 else '')+l+('”' if i==len(lines)-1 else '')
      parts.append(f'<path fill="{c["ink"]}" d="{path("pfi-400",size,t,W/2,y,anchor="middle")}"/>'); y+=lh
    parts.append('</svg>')
    open(f'{OUT}/{name}-{th}.svg','w').write(''.join(parts))

# ---- cover ----
W,H=1760,1420
S=1
def f(n,s): return ImageFont.truetype(F+n+'.ttf', s)
img=Image.new('RGB',(W,H),'#12110e')
# warm light from top right, like a studio light on the cover
glow=Image.new('L',(W,H),0); g=ImageDraw.Draw(glow)
g.ellipse((800,500,2100,1700),fill=120)
glow=glow.filter(ImageFilter.GaussianBlur(220))
warm=Image.new('RGB',(W,H),'#5a3a12')
img=Image.composite(warm,img,glow)
d=ImageDraw.Draw(img)
ink='#f5f2ea'; mute='#a29e94'; amber='#f2b35a'; rule='#3a3731'
def track(xy,text,font,fill,sp,anchor='l'):
    x,y=xy
    widths=[d.textlength(c,font=font) for c in text]
    total=sum(widths)+sp*(len(text)-1)
    if anchor=='r': x-=total
    if anchor=='m': x-=total/2
    for c,w in zip(text,widths):
        d.text((x,y),c,font=font,fill=fill); x+=w+sp
M=80
fol=f('inter-600',19)
track((M,52),'ISSUE 0.5',fol,mute,3.2)
track((W/2,52),'THE WINDOWS SEARCH ISSUE',fol,mute,3.2,'m')
track((W-M,52),'WINTER 2026',fol,mute,3.2,'r')
d.line((M,92,W-M,92),fill=rule,width=2)
# nameplate
np_=f('pf-900',690)
bb=d.textbbox((0,0),'Seek',font=np_)
sc=(W-2*M)/(bb[2]-bb[0])
np_=f('pf-900',int(690*sc))
bb=d.textbbox((0,0),'Seek',font=np_)
d.text((M-bb[0],130-bb[1]),'Seek',font=np_,fill=ink)

# screenshot, cropped to the window
shot=Image.open(R+'docs/screenshots/search.jpg').convert('RGB').crop((232,72,1968,1382))
sw=1030; sh=round(shot.height*sw/shot.width); shot=shot.resize((sw,sh),Image.LANCZOS)
mask=Image.new('L',(sw,sh),0); ImageDraw.Draw(mask).rounded_rectangle((0,0,sw-1,sh-1),radius=26,fill=255)
sx,sy=W-M-sw+40,600
sh_=Image.new('L',(W,H),0); ImageDraw.Draw(sh_).rounded_rectangle((sx-10,sy+30,sx+sw+10,sy+sh+60),radius=40,fill=200)
sh_=sh_.filter(ImageFilter.GaussianBlur(40))
img=Image.composite(Image.new('RGB',(W,H),'#000'),img,sh_)
img.paste(shot,(sx,sy),mask)
d=ImageDraw.Draw(img)
# cover lines
x=M; y=750
d.text((x,y),'2 ms',font=f('pf-900',120),fill=amber); y+=148
for t in ['median per keystroke,','typed live over 109,000 files']:
    d.text((x,y),t,font=f('inter-500',27),fill=ink); y+=38
y+=34; d.line((x,y,x+300,y),fill=rule,width=2); y+=34
for t in ['It reads inside','your documents']:
    d.text((x,y),t,font=f('pfi-700',46),fill=ink); y+=56
y+=8; d.text((x,y),'PDF, Word, Excel, PowerPoint, code',font=f('inter-400',26),fill=mute); y+=32
y+=34; d.line((x,y,x+300,y),fill=rule,width=2); y+=34
d.text((x,y),'Nothing leaves your PC',font=f('pfi-700',46),fill=ink); y+=64
d.text((x,y),'No account, no telemetry',font=f('inter-400',26),fill=mute); y+=32
img.save(OUT+'/cover.jpg',quality=88,optimize=True,progressive=True)
