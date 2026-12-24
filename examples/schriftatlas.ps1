# Erzeugt src/schrift.png: ASCII 32..127 aus JetBrains Mono (OFL) als Abstandsfeld, 16x6 Zellen zu 64x128.
param($font="$env:LOCALAPPDATA\Microsoft\Windows\Fonts\JetBrainsMonoNLNerdFontMono-Bold.ttf",$to="$PSScriptRoot\..\src\schrift.png")
if(!(Test-Path $font)){$font="C:\Windows\Fonts\"+(Split-Path $font -Leaf)}
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System;using System.Drawing;using System.Drawing.Text;using System.Drawing.Imaging;using System.Threading.Tasks;using System.Runtime.InteropServices;
public static class A{public static string Go(string font,string to){
 var fc=new PrivateFontCollection();fc.AddFontFile(font);var fam=fc.Families[0];const int W=256,H=512,S=32;var o=new byte[1024*768];
 var f=new Font(fam,384,FontStyle.Bold,GraphicsUnit.Pixel);
 var fmt=new StringFormat(StringFormat.GenericTypographic);fmt.FormatFlags|=StringFormatFlags.MeasureTrailingSpaces|StringFormatFlags.NoClip;
 for(int c=33;c<127;c++){var on=new bool[W*H];using(var b=new Bitmap(W,H,PixelFormat.Format32bppArgb))using(var g=Graphics.FromImage(b)){
   g.Clear(Color.Black);g.TextRenderingHint=TextRenderingHint.AntiAlias;var m=g.MeasureString(((char)c).ToString(),f,new PointF(0,0),fmt);
   g.DrawString(((char)c).ToString(),f,Brushes.White,(W-m.Width)/2,(H-m.Height)/2,fmt);
   var d=b.LockBits(new Rectangle(0,0,W,H),ImageLockMode.ReadOnly,PixelFormat.Format32bppArgb);var px=new int[W*H];Marshal.Copy(d.Scan0,px,0,px.Length);b.UnlockBits(d);
   for(int i=0;i<px.Length;i++)on[i]=((px[i]>>8)&255)>127;}
  int cx=((c-32)%16)*64,cy=((c-32)/16)*128;
  Parallel.For(0,128,y=>{for(int x=0;x<64;x++){int X=x*4+2,Y=y*4+2;bool me=on[Y*W+X];int best=S*S;
   for(int dy=-S;dy<=S;dy++){int yy=Y+dy;for(int dx=-S;dx<=S;dx++){int dd=dx*dx+dy*dy;if(dd>=best)continue;int xx=X+dx;bool v=xx>=0&&yy>=0&&xx<W&&yy<H&&on[yy*W+xx];if(v!=me)best=dd;}}
   double q=Math.Sqrt(best)/S;o[(cy+y)*1024+cx+x]=(byte)Math.Max(0,Math.Min(255,127.5+(me?q:-q)*127.5));}});}
 using(var b=new Bitmap(1024,768,PixelFormat.Format24bppRgb)){var d=b.LockBits(new Rectangle(0,0,1024,768),ImageLockMode.WriteOnly,PixelFormat.Format24bppRgb);
  for(int y=0;y<768;y++){var r=new byte[3072];for(int x=0;x<1024;x++)r[x*3]=r[x*3+1]=r[x*3+2]=o[y*1024+x];Marshal.Copy(r,0,d.Scan0+y*d.Stride,3072);}
  b.UnlockBits(d);b.Save(to);}return fam.Name;}}
'@
[A]::Go((Resolve-Path $font).Path,[IO.Path]::GetFullPath($to))
