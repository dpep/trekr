class Widget < Base
  def label
    [@name, @color, @size, @@count, @unset]
  end

  def rename(to)
    @name = to
  end
end
