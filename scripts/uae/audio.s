; SPDX-License-Identifier: GPL-3.0-only
; Writes random values to random Paula registers at random times.
; paula.py assembles this with ROM, SIZE, SEED and ATTACH.
; ATTACH limits the ADKCON bits the program may touch.
WAVES	equ	$1000

	org	ROM
	dc.l	$4000,start

rand	macro			; 16-bit LCG in D7
	mulu	#25173,d7
	add.w	#13849,d7
	move.w	d7,\1
	ror.w	#5,\1
	endm

start	move.b	#3,$bfe201
	move.b	#2,$bfe001
	lea	$dff000,a6
	move.w	#$7fff,d0
	move.w	d0,$9a(a6)
	move.w	d0,$9c(a6)
	move.w	d0,$96(a6)
	move.w	d0,$9e(a6)
	move.w	#SEED,d7
	lea	WAVES,a0	; short periods, then full-scale samples
	move.w	#1023,d2
.short	rand	d1
	and.w	#$3ff,d1
	move.w	d1,(a0)+
	dbf	d2,.short
	move.w	#1023,d2
.wide	rand	d1
	move.w	d1,(a0)+
	dbf	d2,.wide
	lea	$a0(a6),a5
	moveq	#3,d2
.init	move.l	#WAVES,(a5)
	move.w	#4,4(a5)
	move.w	#200,6(a5)
	move.w	#64,8(a5)
	lea	16(a5),a5
	dbf	d2,.init
	move.w	#$8200,$96(a6)

next	rand	d1
	and.w	#$7f,d1
.delay	dbf	d1,.delay
	rand	d1
	and.w	#$30,d1		; channel
	lea	$a0(a6),a5
	add.w	d1,a5
	rand	d2		; value
	rand	d1
	and.w	#$1c,d1
	jmp	.table(pc,d1.w)
.table	bra.w	.lc
	bra.w	.len
	bra.w	.per
	bra.w	.vol
	bra.w	.dat
	bra.w	.adk
	bra.w	.dma
	bra.w	.irq
.lc	and.w	#$ffe,d2
	add.w	#WAVES,d2
	move.w	d2,2(a5)
	bra	next
.len	and.w	#7,d2
	addq.w	#1,d2
	move.w	d2,4(a5)
	bra	next
.per	and.w	#$1ff,d2
	or.w	#$40,d2
	move.w	d2,6(a5)
	bra	next
.vol	and.w	#$7f,d2
	move.w	d2,8(a5)
	bra	next
.dat	move.w	d2,10(a5)
	bra	next
.adk	and.w	#$8000+ATTACH,d2
	move.w	d2,$9e(a6)
	bra	next
.dma	and.w	#$800f,d2
	move.w	d2,$96(a6)
	bra	next
.irq	and.w	#$8780,d2
	move.w	d2,$9c(a6)
	bra	next

	org	ROM+SIZE-16
	dcb.b	16,0
