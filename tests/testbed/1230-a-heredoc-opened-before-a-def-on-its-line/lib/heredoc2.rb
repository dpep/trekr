class Shop
  def go(c)
    puts(<<~E); def inner(c); a = Widget.new
      a = nil
    E
      a = Gadget.new if c
      a.spin
    end
  end
end
