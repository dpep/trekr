class RouteList
  def draw; yield; end
end

class Planner
  def routes; RouteList.new; end

  def plan
    routes.draw do
      get(:stop)
      leg(:a)
    end
  end

  def get(stop); end

  def leg(x); end
end

class Timetable
  def self.routes; RouteList.new; end

  def self.stop(x); end
end

Timetable.routes.draw do
  post(:noon)
end
