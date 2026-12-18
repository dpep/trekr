class Widget
  def show(gadget)
    gadget.tally
  end

  private

  def tally; end
end

class Gadget
  def tally; end
end

class Report
  def build(widget)
    widget.tally
  end
end

class Ghost
  def method_missing(name, *args)
    name == :spook ? :boo : super
  end

  def respond_to_missing?(name, include_private = false)
    name == :spook || super
  end

  private

  def spook; end
end

Ghost.new.spook
