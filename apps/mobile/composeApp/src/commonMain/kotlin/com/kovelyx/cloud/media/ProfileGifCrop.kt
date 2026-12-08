package com.kovelyx.cloud.media

/** Lossless palette-index crop of GIF frames; timing, looping and transparency are preserved.
 *  Refuse malformed/oversized input rather than flattening animation or altering the source.
 */
internal object ProfileGifCrop {
    private const val LIMIT = 18_000_000
    private class Bytes(private val limit: Int = LIMIT) {
        private var buf = ByteArray(1024)
        var size = 0; private set
        fun put(v: Int) {
            require(size < limit) { "GIF recadre trop volumineux (18 Mo maximum)." }
            if(size == buf.size) buf = buf.copyOf(minOf(limit,buf.size*2))
            buf[size++] = v.toByte()
        }
        fun put(values: ByteArray) { values.forEach { put(it.toInt() and 255) } }
        fun short(v: Int) { put(v); put(v ushr 8) }
        fun array() = buf.copyOf(size)
    }
    private class Reader(val data: ByteArray) {
        var pos = 0
        fun byte(): Int { require(pos < data.size) { "GIF tronque" }; return data[pos++].toInt() and 255 }
        fun short() = byte() or (byte() shl 8)
        fun take(n: Int): ByteArray { require(n >= 0 && n <= data.size-pos); return data.copyOfRange(pos,pos+n).also { pos+=n } }
        fun blocks(): ByteArray { val b=Bytes(); while(true) { val n=byte(); if(n==0)return b.array(); b.put(take(n)) } }
        fun skipBlocks() { while(true) { val n=byte(); if(n==0)return; require(n<=data.size-pos); pos+=n } }
    }
    fun size(input: ByteArray): CropSize {
        require(input.size in 13..LIMIT)
        require(input.copyOfRange(0,6).decodeToString() in setOf("GIF87a","GIF89a"))
        return Reader(input).let { it.take(6); CropSize(it.short(),it.short()) }
    }
    fun crop(input: ByteArray, rect: CropRect): ByteArray {
        val canvas=size(input)
        require(rect.left>=0 && rect.top>=0 && rect.width>0 && rect.height>0 &&
            rect.left.toLong()+rect.width<=canvas.width && rect.top.toLong()+rect.height<=canvas.height)
        if(rect==CropRect(0,0,canvas.width,canvas.height))return input.copyOf()
        val r=Reader(input); val out=Bytes()
        r.take(10); out.put("GIF89a".encodeToByteArray()); out.short(rect.width); out.short(rect.height)
        val flags=r.byte(); out.put(flags); out.put(r.byte()); out.put(r.byte())
        if(flags and 128 != 0)out.put(r.take(3*(2 shl (flags and 7))))
        var gce:ByteArray?=null; var frames=0; var decoded=0L
        while(true) {
            val start=r.pos
            when(val code=r.byte()) {
                0x3b -> { require(frames>0 && gce==null); out.put(code); return out.array() }
                0x21 -> {
                    when(r.byte()) {
                        0xf9 -> {
                            require(gce==null && r.byte()==4); r.take(4); require(r.byte()==0)
                            gce=input.copyOfRange(start,r.pos)
                        }
                        0x01 -> error("GIF avec texte integre non pris en charge")
                        else -> { r.skipBlocks(); out.put(input.copyOfRange(start,r.pos)) }
                    }
                }
                0x2c -> {
                    require(++frames<=3000) { "GIF trop long" }
                    val x=r.short(); val y=r.short(); val w=r.short(); val h=r.short(); val f=r.byte()
                    require(w>0 && h>0 && x+w<=canvas.width && y+h<=canvas.height)
                    val palette=if(f and 128!=0)r.take(3*(2 shl (f and 7))) else ByteArray(0)
                    require(palette.isNotEmpty() || flags and 128!=0)
                    val minCode=r.byte(); require(minCode in 2..8)
                    val blockStart=r.pos; r.skipBlocks(); val blockEnd=r.pos
                    val l=maxOf(x,rect.left); val t=maxOf(y,rect.top)
                    val right=minOf(x+w,rect.left+rect.width); val bottom=minOf(y+h,rect.top+rect.height)
                    if(l>=right || t>=bottom) {
                        val control=gce?.copyOf() ?: byteArrayOf(0x21,0xf9.toByte(),4,0,0,0,0,0)
                        control[3]=((control[3].toInt() and 2) or 5).toByte(); control[6]=0
                        out.put(control); out.put(0x2c); out.short(0);out.short(0);out.short(1);out.short(1)
                        out.put(0x80);out.put(ByteArray(6));out.put(2);writeBlocks(out,encode(byteArrayOf(0),2))
                    } else {
                        gce?.let(out::put)
                        val cw=right-l; val ch=bottom-t
                        out.put(0x2c);out.short(l-rect.left);out.short(t-rect.top);out.short(cw);out.short(ch)
                        val unchanged=l==x && t==y && cw==w && ch==h
                        out.put(if(unchanged)f else f and 0xbf);out.put(palette);out.put(minCode)
                        if(unchanged)out.put(input.copyOfRange(blockStart,blockEnd)) else {
                            decoded+=w.toLong()*h;require(decoded<=240_000_000L) { "GIF trop complexe a recadrer" }
                            r.pos=blockStart;val pixels=decode(r.blocks(),minCode,w*h);require(r.pos==blockEnd)
                            val rows=IntArray(h)
                            if(f and 64==0)for(row in 0 until h)rows[row]=row else {
                                var n=0
                                for((first,step) in listOf(0 to 8,4 to 8,2 to 4,1 to 2))for(row in first until h step step)rows[row]=n++
                            }
                            val cut=ByteArray(cw*ch)
                            for(row in 0 until ch){val from=rows[t-y+row]*w+l-x;pixels.copyInto(cut,row*cw,from,from+cw)}
                            writeBlocks(out,encode(cut,minCode))
                        }
                    }
                    gce=null
                }
                else -> error("Bloc GIF invalide")
            }
        }
    }
    private fun writeBlocks(out:Bytes, compressed:ByteArray) {
        var i=0
        while(i<compressed.size){val n=minOf(255,compressed.size-i);out.put(n);out.put(compressed.copyOfRange(i,i+n));i+=n}
        out.put(0)
    }
    private fun decode(data:ByteArray,min:Int,count:Int):ByteArray {
        val clear=1 shl min;val end=clear+1;val prefix=IntArray(4096);val suffix=ByteArray(4096);val stack=ByteArray(4097)
        for(i in 0 until clear)suffix[i]=i.toByte()
        var width=min+1;var next=end+1;var previous=-1;var first=0;var bit=0;var written=0
        val result=ByteArray(count)
        fun read():Int { require(bit+width<=data.size*8);var v=0;for(i in 0 until width){v=v or (((data[bit ushr 3].toInt() ushr (bit and 7)) and 1) shl i);bit++};return v }
        while(true){
            val code=read()
            if(code==clear){width=min+1;next=end+1;previous=-1;continue}
            if(code==end){require(written==count);return result}
            require(code<next || (code==next && previous>=0 && next<4096))
            var current=code;var n=0
            if(code==next){stack[n++]=first.toByte();current=previous}
            while(current>=clear){require(current in (end+1) until next && n<4096);stack[n++]=suffix[current];current=prefix[current]}
            require(current in 0 until clear);first=current;stack[n++]=first.toByte()
            require(written+n<=count);while(n>0)result[written++]=stack[--n]
            if(previous>=0 && next<4096){prefix[next]=previous;suffix[next]=first.toByte();next++;if(next==(1 shl width)&&width<12)width++}
            previous=code
        }
    }
    private fun encode(pixels:ByteArray,min:Int):ByteArray {
        require(pixels.isNotEmpty())
        val clear=1 shl min;val end=clear+1;val out=Bytes();val dict=HashMap<Int,Int>(4096)
        var width=min+1;var decoderNext=end+1;var first=true;var next=end+1;var bits=0;var buffer=0
        fun write(code:Int){
            buffer=buffer or (code shl bits);bits+=width
            while(bits>=8){out.put(buffer and 255);buffer=buffer ushr 8;bits-=8}
            if(code==clear){width=min+1;decoderNext=end+1;first=true}
            else if(code!=end){if(!first && decoderNext<4096){decoderNext++;if(decoderNext==(1 shl width)&&width<12)width++};first=false}
        }
        write(clear);var p=pixels[0].toInt() and 255;require(p<clear)
        for(i in 1 until pixels.size){val k=pixels[i].toInt() and 255;require(k<clear);val token=(p shl 8) or k;val found=dict[token]
            if(found!=null)p=found else {write(p);if(next<4096)dict[token]=next++ else {write(clear);dict.clear();next=end+1};p=k}}
        write(p);write(end);if(bits>0)out.put(buffer and 255);return out.array()
    }
}
