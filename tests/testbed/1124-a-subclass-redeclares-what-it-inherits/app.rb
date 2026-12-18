class Base
  def shown; end

  private

  def guarded; end
end

class Opened < Base
  public :guarded
end

class Closed < Base
  private :shown
end

Opened.new.guarded
Base.new.guarded
Closed.new.shown
Base.new.shown
